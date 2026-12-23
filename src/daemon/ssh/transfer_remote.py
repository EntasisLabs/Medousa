# Fixed protocol helper. All request data comes from stdin, never shell argv.
import hashlib
import json
import os
import stat
import signal
import sys
import tempfile
import uuid

source = sys.stdin.buffer
sink = sys.stdout.buffer
parent = None
staged = None
published = False

def interrupted(_signum, _frame):
    raise InterruptedError()

for sig in (signal.SIGHUP, signal.SIGTERM, signal.SIGINT, signal.SIGALRM):
    signal.signal(sig, interrupted)
signal.alarm(1800)
try:
    request = json.loads(source.readline(8193))
    parts = request['path'].split('/')
    if parts[0] != '' or any(p in ('', '.', '..') for p in parts[1:]):
        raise ValueError('path')
    size = request['size_bytes']
    if size is not None and (not isinstance(size, int) or not 0 <= size <= 512 * 1024 * 1024):
        raise ValueError('size')
    parent = os.open('/', os.O_RDONLY | os.O_DIRECTORY)
    for part in parts[1:-1]:
        if request['restricted']:
            info = os.fstat(parent)
            if sys.platform not in ('linux', 'darwin') or info.st_uid not in (0, os.geteuid()) or info.st_mode & 0o022:
                raise ValueError('unstable restricted ancestor')
        next_parent = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
        os.close(parent)
        parent = next_parent
    if request['restricted']:
        info = os.fstat(parent)
        if sys.platform not in ('linux', 'darwin') or info.st_uid not in (0, os.geteuid()) or info.st_mode & 0o022:
            raise ValueError('untrusted restricted parent')
    leaf = parts[-1]

    def copy_verified(src, dst):
        digest = hashlib.sha256()
        remaining = size
        while remaining:
            data = src.read(min(65536, remaining))
            if not data:
                raise ValueError('short read')
            dst.write(data)
            digest.update(data)
            remaining -= len(data)
        if src.read(1) or digest.hexdigest() != request['sha256']:
            raise ValueError('content mismatch')
        dst.flush()

    if request['direction'] == 'upload':
        name = '.medousa-transfer-' + uuid.uuid4().hex
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=parent)
        staged = name
        with os.fdopen(fd, 'wb') as output:
            copy_verified(source, output)
            os.fsync(output.fileno())
        # Atomic no-clobber. Both names are relative to the held parent.
        previous_mask = signal.pthread_sigmask(signal.SIG_BLOCK, (signal.SIGHUP, signal.SIGTERM, signal.SIGINT, signal.SIGALRM))
        try:
            os.link(staged, leaf, src_dir_fd=parent, dst_dir_fd=parent, follow_symlinks=False)
            published = True
        finally:
            signal.pthread_sigmask(signal.SIG_SETMASK, previous_mask)
        os.unlink(staged, dir_fd=parent)
        staged = None
        os.fsync(parent)
        sink.write(b'OK\n')
    elif request['direction'] == 'download':
        fd = os.open(leaf, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        with os.fdopen(fd, 'rb') as input_file, tempfile.TemporaryFile() as snapshot:
            info = os.fstat(input_file.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise ValueError('source')
            digest = hashlib.sha256()
            actual_size = 0
            while True:
                data = input_file.read(65536)
                if not data:
                    break
                actual_size += len(data)
                if actual_size > 512 * 1024 * 1024:
                    raise ValueError('size')
                digest.update(data)
                snapshot.write(data)
            actual_hash = digest.hexdigest()
            if size is not None and (size != actual_size or request['sha256'] != actual_hash):
                raise ValueError('content mismatch')
            snapshot.seek(0)
            sink.write(b'OK\n')
            sink.write(actual_size.to_bytes(8, 'big'))
            sink.write(actual_hash.encode('ascii'))
            while True:
                data = snapshot.read(65536)
                if not data:
                    break
                sink.write(data)
    else:
        raise ValueError('direction')
    sink.flush()
except Exception:
    # Never report raw paths, exception text, or file contents.
    if not published:
        try:
            sink.write(b'NO\n')
            sink.flush()
        except OSError:
            pass
    sys.exit(1)
finally:
    if staged is not None:
        try:
            os.unlink(staged, dir_fd=parent)
        except OSError:
            pass
    if parent is not None:
        os.close(parent)
