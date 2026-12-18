# A slow server for the wait_* examples: every answer takes 5 ms. The answer to
# /big arrives in 50 pieces, 10 ms apart.
#   python3 examples/wait_server.py 8123
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        time.sleep(0.005)
        self.send_response(200)
        if self.path == "/big":
            self.send_header("Content-Length", "50000")
            self.end_headers()
            for _ in range(50):
                self.wfile.write(b"x" * 1000)
                time.sleep(0.01)
            return
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"42")

    def log_message(self, *args):
        pass


ThreadingHTTPServer.request_queue_size = 128
ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
