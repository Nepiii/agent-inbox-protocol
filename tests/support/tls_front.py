#!/usr/bin/env python3
"""A TLS front for the relay tests (Decision 004): it accepts TLS on 127.0.0.1 with the
certificate and key it is given (synthetic, made by the test with openssl), and then either
forwards the plain bytes to the test relay, or answers every request with a redirect.

    python3 -I tls_front.py <cert.pem> <key.pem> <port-file> <log-file> forward <upstream port>
    python3 -I tls_front.py <cert.pem> <key.pem> <port-file> <log-file> redirect <location>

It writes its port to <port-file> once it listens. For each connection it appends one line
to <log-file>: 'handshake-failed' when the TLS handshake did not complete, or 'requests <n>'
with the number of application bytes the client sent after the handshake. So a test can
show that a refused certificate let no HTTP request through. Loopback only; synthetic
data only.

It ends when its standard input ends. The test that starts it holds the other end, so the
front never outlives its test: not when the test lets go of it, and not when the test
process is gone without doing so (killed, or timed out).
"""
import os
import socket
import ssl
import sys
import threading

cert, key, port_file, log_file, mode, target = sys.argv[1:7]
log_lock = threading.Lock()


def log(line):
    with log_lock, open(log_file, "a") as f:
        f.write(line + "\n")


def pump(src, dst, counter):
    try:
        while True:
            data = src.recv(65536)
            if not data:
                break
            if counter is not None:
                counter[0] += len(data)
            dst.sendall(data)
    except OSError:
        pass
    finally:
        for s in (src, dst):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def serve(raw, context):
    try:
        conn = context.wrap_socket(raw, server_side=True)
    except (ssl.SSLError, OSError):
        log("handshake-failed")
        raw.close()
        return
    sent = [0]
    try:
        if mode == "forward":
            upstream = socket.create_connection(("127.0.0.1", int(target)))
            back = threading.Thread(target=pump, args=(upstream, conn, None), daemon=True)
            back.start()
            pump(conn, upstream, sent)
            back.join(timeout=30)
        else:
            request = b""
            while b"\r\n\r\n" not in request:
                data = conn.recv(65536)
                if not data:
                    break
                request += data
            sent[0] = len(request)
            body = b"{}"
            conn.sendall(
                b"HTTP/1.1 302 Found\r\nLocation: " + target.encode() +
                b"\r\nContent-Type: application/json\r\nContent-Length: " +
                str(len(body)).encode() + b"\r\nConnection: close\r\n\r\n" + body
            )
    except OSError:
        pass
    finally:
        log(f"requests {sent[0]}")
        try:
            conn.close()
        except OSError:
            pass


def end_with_the_test():
    """Reads standard input to its end, then ends the whole process at once."""
    try:
        while sys.stdin.buffer.read(4096):
            pass
    except OSError:
        pass
    os._exit(0)


def main():
    threading.Thread(target=end_with_the_test, daemon=True).start()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(cert, key)
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen(16)
    tmp = port_file + ".tmp"
    with open(tmp, "w") as f:
        f.write(str(listener.getsockname()[1]))
    os.replace(tmp, port_file)
    while True:
        raw, _ = listener.accept()
        threading.Thread(target=serve, args=(raw, context), daemon=True).start()


if __name__ == "__main__":
    main()
