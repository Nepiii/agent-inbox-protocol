#!/usr/bin/env python3
"""Forwards connections on 127.0.0.1:<port> to the sandboxed relay's Unix socket (#47).

The relay runs with no network (scripts/relay-sandbox.sh) and listens only on a Unix
socket in its own directory. This is how the agent on the same machine reaches it, at
http://127.0.0.1:<port>. Standard library only. It listens on 127.0.0.1 and nowhere
else: any other address is refused before anything is bound. It opens no connection
except to the socket it was given, which must be a socket of the current user. It
lives no longer than the process that started it: when that one is gone, however it
ended, the forwarder stops too.

    python3 -I scripts/relay-forward.py --listen 127.0.0.1:<port> --socket <path> --parent <pid>
        [--port-file <path>]

With --port-file, the port it listens on is written to that file once it listens: into
a fresh private temporary file, then renamed over it, so the file never holds a partial
number and is never an existing file reused. Port 0 (which needs
--port-file) lets the system choose a free port: nothing picks a port and releases it
for another process to take first.
"""

import argparse
import asyncio
import os
import stat
import sys
import tempfile

# The most connections forwarded at once; a further one is closed at once.
MAX_CONNECTIONS = 64
# How often the forwarder checks that the process that started it is still there.
PARENT_CHECK_SECONDS = 0.25
CHUNK = 64 * 1024


def refuse(message):
    print(f"relay-forward: {message}", file=sys.stderr)
    sys.exit(2)


def parse(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--listen", required=True, help="127.0.0.1:<port>")
    parser.add_argument("--socket", required=True, help="the relay's Unix socket")
    parser.add_argument(
        "--parent", required=True, help="the pid of the process that starts it"
    )
    parser.add_argument(
        "--port-file", help="where to write the port it listens on, once it listens"
    )
    args = parser.parse_args(argv)
    host, sep, port = args.listen.rpartition(":")
    if not sep or host != "127.0.0.1":
        refuse("it listens on 127.0.0.1 only; nothing was bound")
    if not port.isdigit() or not 0 <= int(port) <= 65535:
        refuse("the port is a number from 0 to 65535")
    if int(port) == 0 and not args.port_file:
        refuse("port 0 needs --port-file, to tell which port was chosen; nothing was bound")
    # Made absolute now: the forwarder changes to the socket's directory before serving.
    port_file = os.path.abspath(args.port_file) if args.port_file else None
    # The starter names itself before the forwarder exists. If it is not this process's
    # parent now (it ended before this check, or another process started it), nothing is
    # bound: an adoptive parent is never taken for the starter.
    if not args.parent.isdigit() or int(args.parent) != os.getppid():
        refuse("the process that started it is not the one named by --parent; nothing was bound")
    try:
        info = os.lstat(args.socket)
    except OSError:
        refuse("the relay's socket does not exist")
    if not stat.S_ISSOCK(info.st_mode) or info.st_uid != os.geteuid():
        refuse("the relay's socket is not a socket of the current user")
    return int(port), args.socket, int(args.parent), port_file


async def pipe(reader, writer):
    try:
        while True:
            data = await reader.read(CHUNK)
            if not data:
                break
            writer.write(data)
            await writer.drain()
        if writer.can_write_eof():
            writer.write_eof()
    except (ConnectionError, OSError):
        pass


def announce(port_file, port):
    """Writes the port to port_file: into a fresh private temporary file of its own in the
    same directory (created exclusively, mode 0600, never an existing file), then renamed
    over port_file. A reader sees no file, or the whole number in a private file. On any
    failure the temporary file is removed."""
    fd, temp = tempfile.mkstemp(prefix=".forward-port-", dir=os.path.dirname(port_file))
    try:
        with os.fdopen(fd, "w") as f:
            f.write(f"{port}\n")
        os.replace(temp, port_file)
    except BaseException:
        try:
            os.unlink(temp)
        except OSError:
            pass
        raise


async def serve(port, path, parent, port_file):
    # Every connection's two ends, so that they can be torn down at once.
    open_streams = set()
    handlers = set()

    async def handle(client_reader, client_writer):
        if len(handlers) >= MAX_CONNECTIONS:
            client_writer.transport.abort()
            return
        task = asyncio.current_task()
        handlers.add(task)
        open_streams.add(client_writer)
        relay_writer = None
        try:
            try:
                relay_reader, relay_writer = await asyncio.open_unix_connection(path)
            except OSError:
                return
            open_streams.add(relay_writer)
            await asyncio.gather(
                pipe(client_reader, relay_writer), pipe(relay_reader, client_writer)
            )
        finally:
            for writer in (client_writer, relay_writer):
                if writer is not None:
                    open_streams.discard(writer)
                    writer.close()
            handlers.discard(task)

    async def orphaned():
        # The parent named at start is gone once this process has another one.
        while os.getppid() == parent:
            await asyncio.sleep(PARENT_CHECK_SECONDS)

    server = await asyncio.start_server(handle, host="127.0.0.1", port=port)
    if port_file:
        announce(port_file, server.sockets[0].getsockname()[1])
    serving = asyncio.ensure_future(server.serve_forever())
    try:
        await orphaned()
    finally:
        # The starter is gone: no new connection, and every open one is torn down on
        # both sides at once (idle or half-open included), without waiting for a client.
        server.close()
        serving.cancel()
        for writer in list(open_streams):
            writer.transport.abort()
        for task in list(handlers):
            task.cancel()
        await asyncio.gather(serving, *handlers, return_exceptions=True)


def main():
    port, path, parent, port_file = parse(sys.argv[1:])
    # Connected to by its name inside its directory: a socket address is limited to 107
    # bytes, and the project folder can be deeper than that.
    os.chdir(os.path.dirname(os.path.abspath(path)))
    path = os.path.basename(path)
    try:
        asyncio.run(serve(port, path, parent, port_file))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
