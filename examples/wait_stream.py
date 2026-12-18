# One big answer that arrives slowly. This is a single request, so advice about
# sending many requests at once would be wrong. Needs wait_server.py.
import socket
import sys

server = socket.create_connection(("127.0.0.1", int(sys.argv[1])))
server.sendall(b"GET /big HTTP/1.0\r\n\r\n")
size = 0
while part := server.recv(65536):
    size += len(part)
print(size > 50000)
