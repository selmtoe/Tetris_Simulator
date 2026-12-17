import socket, sys
s = socket.create_connection(("127.0.0.1", 8977), timeout=600)
s.sendall((" ".join(sys.argv[1:]) + "\n").encode())
print(s.makefile(encoding="utf-8").read(), end="")
