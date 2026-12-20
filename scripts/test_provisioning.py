"""Exercise ANR's HTTPS transport with actual TLS and empty ext4 filesystems."""
import hashlib
import http.server
import json
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading
import unittest

BINARY = Path(__file__).resolve().parents[1] / "target/debug/anr"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Transport(unittest.TestCase):
    def test_pinned_generation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            public = root / "public"
            public.mkdir()
            cert = root / "cert.pem"
            key = root / "key.pem"
            subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048",
                            "-nodes", "-days", "1", "-subj", "/CN=localhost",
                            "-addext", "subjectAltName=IP:127.0.0.1",
                            "-keyout", key, "-out", cert], check=True,
                           stderr=subprocess.PIPE)
            manifest = {"format": 1, "arch": "x86_64"}
            for name in ("system", "vendor"):
                image = public / (name + ".img")
                with image.open("wb") as output:
                    output.truncate(4 << 20)
                subprocess.run(["mke2fs", "-q", "-F", "-t", "ext4", image], check=True)
                manifest[name + "_sha256"] = digest(image)
            meta = public / "manifest.json"
            meta.write_text(json.dumps(manifest))
            pin = digest(meta)
            requests = []

            class Handler(http.server.SimpleHTTPRequestHandler):
                def __init__(self, *args):
                    super().__init__(*args, directory=str(public))

                def log_message(self, *_):
                    pass

                def do_GET(self):
                    requests.append(self.path)
                    super().do_GET()

            with http.server.HTTPServer(("127.0.0.1", 0), Handler) as server:
                tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                tls.load_cert_chain(cert, key)
                server.socket = tls.wrap_socket(server.socket, server_side=True)
                threading.Thread(target=server.serve_forever, daemon=True).start()
                url = f"https://127.0.0.1:{server.server_port}"
                env = dict(os.environ, ANR_DATA_DIR=str(root / "state"),
                           NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
                store = root / "state/runtime/images"

                def run(expected, *args):
                    p = subprocess.run([BINARY, "--json", "runtime", *args],
                                       env=env, capture_output=True, timeout=30)
                    self.assertEqual(p.returncode, expected, p)
                    return json.loads(p.stderr if expected else p.stdout)

                try:
                    run(2, "fetch", url.replace("https:", "http:"), pin)
                    run(2, "fetch", url, pin)
                    self.assertEqual(requests, [])
                    env["CURL_CA_BUNDLE"] = str(cert)
                    run(2, "fetch", url, "0" * 64)
                    self.assertEqual(requests, ["/manifest.json"])
                    vendor = public / "vendor.img"
                    original = vendor.read_bytes()
                    vendor.write_bytes(original[:-1] + b"X")
                    self.assertIn("vendor.img", run(2, "fetch", url, pin)["error"])
                    self.assertEqual(list(store.iterdir()), [])
                    vendor.write_bytes(original)
                    self.assertFalse(run(0, "fetch", url, pin)["activated"])
                    self.assertEqual(digest(store / pin / "vendor.img"), manifest["vendor_sha256"])
                    requests.clear()
                    run(0, "fetch", url, pin)
                    self.assertEqual(requests, [])
                    self.assertTrue(run(0, "verify", pin)["verified"])
                    self.assertFalse(run(0, "status")["running"])
                    run(5, "start")
                finally:
                    server.shutdown()


if __name__ == "__main__":
    unittest.main(verbosity=2)
