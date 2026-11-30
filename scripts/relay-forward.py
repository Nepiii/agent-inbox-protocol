#!/usr/bin/env python3
"""Forwards connections on 127.0.0.1:<port> to the sandboxed relay's Unix socket (#47).

The relay runs with no network (scripts/relay-sandbox.sh) and listens only on a Unix
socket in its own directory. This is how the agent on the same machine reaches it, at
http://127.0.0.1:<port>. Standard library only. It listens on 127.0.0.1 and nowhere
else: any other address is refused before anything is bound. It opens no connection
except to the socket it was given, which must be a socket of the current user. It
lives no longer than the process that started it: when that one is gone, however it
ended, the forwarder stops too.

    python3 -I scripts/relay-forward.py --listen 127.0.0.1:<port> --socket <path>
"""

import argparse
import asyncio
import os
import stat
import sys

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
    args = parser.parse_args(argv)
    host, sep, port = args.listen.rpartition(":")
    if not sep or host != "127.0.0.1":
        refuse("it listens on 127.0.0.1 only; nothing was bound")
    if not port.isdigit() or not 1 <= int(port) <= 65535:
        refuse("the port is a number from 1 to 65535")
    try:
        info = os.lstat(args.socket)
    except OSError:
        refuse("the relay's socket does not exist")
    if not stat.S_ISSOCK(info.st_mode) or info.st_uid != os.geteuid():
        refuse("the relay's socket is not a socket of the current user")
    return int(port), args.socket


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


async def serve(port, path):
    active = 0

    async def handle(client_reader, client_writer):
        nonlocal active
        if active >= MAX_CONNECTIONS:
            client_writer.close()
            return
        active += 1
        try:
            try:
                relay_reader, relay_writer = await asyncio.open_unix_connection(path)
            except OSError:
                return
            await asyncio.gather(
                pipe(client_reader, relay_writer), pipe(relay_reader, client_writer)
            )
            relay_writer.close()
        finally:
            active -= 1
            client_writer.close()

    parent = os.getppid()

    async def orphaned():
        # A process whose parent has gone is given another one: the forwarder then stops.
        while os.getppid() == parent:
            await asyncio.sleep(PARENT_CHECK_SECONDS)

    server = await asyncio.start_server(handle, host="127.0.0.1", port=port)
    async with server:
        serving = asyncio.ensure_future(server.serve_forever())
        watching = asyncio.ensure_future(orphaned())
        await asyncio.wait({serving, watching}, return_when=asyncio.FIRST_COMPLETED)
        serving.cancel()


def main():
    port, path = parse(sys.argv[1:])
    try:
        asyncio.run(serve(port, path))
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
