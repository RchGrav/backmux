"""Strict Python/OpenSSL interoperability for generated Backmux LAN certificates."""

import socket
import ssl
import sys
import threading

ca_path, chain_path, key_path, expected_error = sys.argv[1:]
server_context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
server_context.load_cert_chain(chain_path, key_path)
client_context = ssl.create_default_context(cafile=ca_path)
client_context.verify_flags |= ssl.VERIFY_X509_STRICT
assert client_context.check_hostname
assert client_context.verify_mode == ssl.CERT_REQUIRED
server_errors = []

with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)
    listener.settimeout(10)
    address = listener.getsockname()

    def serve():
        try:
            connection, _ = listener.accept()
            with connection:
                connection.settimeout(10)
                with server_context.wrap_socket(connection, server_side=True) as stream:
                    assert stream.recv(4) == b"ping"
                    stream.sendall(b"pong")
        except Exception as error:
            server_errors.append(error)

    server = threading.Thread(target=serve)
    server.start()
    try:
        with socket.create_connection(address, timeout=10) as connection:
            try:
                with client_context.wrap_socket(connection, server_hostname="localhost") as stream:
                    assert not expected_error, "Strict TLS unexpectedly accepted the legacy leaf"
                    stream.sendall(b"ping")
                    assert stream.recv(4) == b"pong"
            except ssl.SSLCertVerificationError as error:
                assert expected_error, str(error)
                assert expected_error in error.verify_message, str(error)
    finally:
        server.join(timeout=12)
        assert not server.is_alive(), "TLS server did not finish before its socket deadline"

if expected_error:
    assert len(server_errors) == 1 and isinstance(server_errors[0], ssl.SSLError), server_errors
    print(f"Strict TLS rejected legacy leaf: {expected_error} ({ssl.OPENSSL_VERSION})")
else:
    assert not server_errors, server_errors
    print(f"Python ssl.create_default_context + VERIFY_X509_STRICT: verified TLS ping/pong ({ssl.OPENSSL_VERSION})")
