import hashlib
import json
import pathlib
import subprocess
import sys
import time
import tempfile
import unittest

HELPER = pathlib.Path(__file__).resolve().parents[2] / 'src/daemon/ssh/transfer_remote.py'

class TransferProtocol(unittest.TestCase):
    def test_binary_and_rejections(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp).resolve()
            path = root / "file ' name"
            data = bytes(range(256)) * 1000
            def run(direction, path, body=b'', digest=hashlib.sha256(data).hexdigest()):
                header = json.dumps(dict(direction=direction, path=str(path), size_bytes=len(data), sha256=digest, restricted=False)).encode() + b'\n'
                return subprocess.run([sys.executable, '-I', str(HELPER)], input=header+body, capture_output=True, timeout=5)
            self.assertEqual(run('upload', path, data).stdout, b'OK\n')
            reply = run('download', path)
            self.assertEqual(reply.returncode, 0)
            self.assertEqual(reply.stdout[:3], b'OK\n')
            self.assertEqual(int.from_bytes(reply.stdout[3:11], 'big'), len(data))
            self.assertEqual(reply.stdout[11:75], hashlib.sha256(data).hexdigest().encode('ascii'))
            self.assertEqual(reply.stdout[75:], data)
            self.assertNotEqual(run('upload', path, data).returncode, 0)
            self.assertEqual(path.read_bytes(), data)
            for body in (data[:-1], data+b'x', b'x'*len(data)):
                self.assertNotEqual(run('upload', root/'bad', body).returncode, 0)
                self.assertFalse((root/'bad').exists())
            link = root/'link'
            link.symlink_to(path)
            self.assertNotEqual(run('download', link).returncode, 0)
            self.assertNotEqual(run('upload', link, data).returncode, 0)
            parent = root/'parent'
            parent.symlink_to(root, target_is_directory=True)
            self.assertNotEqual(run('upload', parent/'bad', data).returncode, 0)
            self.assertNotEqual(run('download', str(root)+'/../'+root.name+'/file').returncode, 0)
            self.assertFalse(list(root.glob('.medousa-transfer-*')))

    def test_interrupt_removes_stage(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp).resolve()
            path = root / 'destination'
            header = json.dumps(dict(direction='upload', path=str(path), size_bytes=1000000, sha256='0'*64, restricted=False)).encode() + b'\n'
            with subprocess.Popen([sys.executable, '-I', str(HELPER)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                proc.stdin.write(header + b'partial')
                proc.stdin.flush()
                deadline = time.monotonic() + 5
                while not list(root.glob('.medousa-transfer-*')) and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertTrue(list(root.glob('.medousa-transfer-*')))
                proc.terminate()
                proc.communicate(timeout=5)
                self.assertNotEqual(proc.returncode, 0)
            self.assertFalse(path.exists())
            self.assertFalse(list(root.glob('.medousa-transfer-*')))

if __name__ == '__main__': unittest.main()
