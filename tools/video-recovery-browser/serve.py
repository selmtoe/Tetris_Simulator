"""Local static preview. No upload, native analysis or remote API endpoints.

--clips DIR (local checks only) also serves the video files directly inside DIR
read-only at /clips/<name>, so a browser test can fetch a clip into a File and
call window.startAnalysis without a file picker.
--save DIR (local checks only) accepts POST /save/<name>.json and writes the
body into DIR, so a test can keep the browser report next to the native one.
"""
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler
from pathlib import Path
from urllib.parse import unquote, urlsplit
import argparse

class StaticHandler(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, '.mjs': 'text/javascript', '.wasm': 'application/wasm'}
    clips = None
    def end_headers(self):
        self.send_header('X-Content-Type-Options', 'nosniff')
        self.send_header('Cache-Control', 'no-cache')
        super().end_headers()
    def translate_path(self, path):
        route = unquote(urlsplit(path).path)
        if self.clips and route.startswith('/clips/'):
            name = route[len('/clips/'):]
            target = self.clips / name
            if '/' not in name and '\\' not in name and target.suffix.lower() in ('.mp4', '.mov') and target.is_file():
                return str(target)
            return str(self.clips / '__missing__')
        return super().translate_path(path)
    save = None
    def do_POST(self):
        name = unquote(urlsplit(self.path).path)[len('/save/'):]
        if not (self.save and self.path.startswith('/save/') and name.endswith('.json') and
                '/' not in name and '\\' not in name and not name.startswith('.')):
            self.send_error(404); return
        length = int(self.headers.get('Content-Length', 0))
        (self.save / name).write_bytes(self.rfile.read(length))
        self.send_response(204); self.end_headers()
    def list_directory(self, path):
        self.send_error(404); return None

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--port', type=int, default=8768)
    parser.add_argument('--clips', type=Path, help='serve the videos of this folder at /clips/ (local checks)')
    parser.add_argument('--save', type=Path, help='accept POST /save/<name>.json into this folder (local checks)')
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    StaticHandler.clips = args.clips.resolve() if args.clips else None
    StaticHandler.save = args.save.resolve() if args.save else None
    if StaticHandler.save: StaticHandler.save.mkdir(parents=True, exist_ok=True)
    def handler(*a, **kw): return StaticHandler(*a, directory=str(root), **kw)
    server = ThreadingHTTPServer(('127.0.0.1', args.port), handler)
    print(f'Browser analysis: http://127.0.0.1:{args.port}', flush=True)
    server.serve_forever()
