#!/usr/bin/env python3
"""Installs agent-inbox from a published release, for the person's guide (step 1). Each stage
is checked before the next, and any failure stops it with nothing installed and nothing run
outside its own staging folder. Run it from a fresh clone of this repository, checked out at
the commit the operator gave you:

    python3 -I scripts/install-release.py <tag> <commit> [--musl] [--digest <sha256>]

1. The clone: HEAD is <commit>, <tag> points at it, no tracked file is changed, and this
   script's own bytes are the ones committed at <commit>.
2. The platform: macOS on Apple silicon, Linux x86_64 or Linux aarch64 (--musl: the static
   build, Linux x86_64 only). Anything else stops before any download.
3. The destination (~/aip, or AIP_INSTALL_DIR, which must be absolute) must not exist, and
   every folder above it, from / down, must be a real folder (not a link), owned by you or by
   root, that neither your group nor others can write to, by its mode or by an access-control
   entry, as `agent-inbox connect` checks a program's path (so a shared folder such as /tmp is
   refused). Whatever cannot be checked counts as unsafe. Checked before any download.
4. A staging folder of its own (700), made inside that checked parent. The archive and
   SHA256SUMS are downloaded into it with curl, over HTTPS only.
5. SHA256SUMS must hold exactly one well-formed record for the archive, and the archive must
   match it.
6. Provenance, because the checksum came with the archive and proves nothing alone:
   - with the GitHub CLI, signed in: the archive's build provenance attestation must be signed
     by this repository's release workflow at <tag>, built from <commit>, on a GitHub-hosted
     runner;
   - or --digest: the SHA-256 of this exact archive (its tag, commit and platform, glibc or
     musl), as the operator gave it to you through a channel you trust, never one read next
     to the archive.
   With neither, or if either does not match, it stops.
7. The archive must hold exactly two members, the regular files agent-inbox and
   THIRD-PARTY-NOTICES, and nothing else. They are written by this script (not by tar) into
   the staging folder, the program 700 and the notices 600.
8. The staged program is run once by its exact path, and must exit 0 and answer
   "Usage: agent-inbox setup".
9. Only then does the finished staging folder become the destination, in one exclusive and
   atomic rename that fails if the destination exists, even one made a moment ago. There is
   never an empty or partial destination. The staging folder is removed in every case.
"""
import ctypes
import errno
import hashlib
import io
import os
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

REPO = "Nepiii/agent-inbox-protocol"
TAG_RE = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
COMMIT_RE = re.compile(r"[0-9a-f]{40}")
DIGEST_RE = re.compile(r"[0-9a-f]{64}")
RECORD_RE = re.compile(r"([0-9a-f]{64})  (\S+)")
MEMBERS = {"agent-inbox": 0o700, "THIRD-PARTY-NOTICES": 0o600}
MAX_MEMBER = 256 << 20
PLATFORMS = {("Darwin", "arm64"): "macos-arm64", ("Linux", "x86_64"): "linux-x86_64",
             ("Linux", "aarch64"): "linux-aarch64"}
SELF = "scripts/install-release.py"


class Stop(Exception):
    pass


def run(argv, **kw):
    return subprocess.run(argv, capture_output=True, text=True, **kw)


def parse(argv):
    if len(argv) < 2:
        raise SystemExit("usage: python3 -I scripts/install-release.py <tag> <commit> [--musl] [--digest <sha256>]")
    tag, commit, rest = argv[0], argv[1], argv[2:]
    musl, digest = False, None
    while rest:
        if rest[0] == "--musl":
            musl, rest = True, rest[1:]
        elif rest[0] == "--digest" and len(rest) >= 2:
            digest, rest = rest[1], rest[2:]
        else:
            raise SystemExit("usage: python3 -I scripts/install-release.py <tag> <commit> [--musl] [--digest <sha256>]")
    if not TAG_RE.fullmatch(tag):
        raise Stop(f"not a release tag: {tag}")
    if not COMMIT_RE.fullmatch(commit):
        raise Stop("the commit must be the full 40-character one the operator gave you")
    if digest is not None and not DIGEST_RE.fullmatch(digest):
        raise Stop("--digest must be 64 lowercase hexadecimal characters")
    return tag, commit, musl, digest


def check_clone(repo, tag, commit):
    def git(*a):
        r = run(["git", "-C", repo, *a])
        if r.returncode != 0:
            raise Stop(f"git {' '.join(a)} failed in {repo}")
        return r.stdout.strip()
    if git("rev-parse", "HEAD") != commit:
        raise Stop(f"this clone is not at {commit}")
    tagged = run(["git", "-C", repo, "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}^{{commit}}"])
    if tagged.returncode != 0 or tagged.stdout.strip() != commit:
        raise Stop(f"the tag {tag} does not point at {commit} in this clone")
    if git("status", "--porcelain", "--untracked-files=no"):
        raise Stop("this clone has changed files: use a fresh clone at the commit")
    # The bytes that run are the bytes committed at that commit (HEAD alone says nothing about
    # the working tree).
    with open(os.path.join(repo, SELF), "rb") as f:
        here = f.read()
    blob = subprocess.run(["git", "-C", repo, "show", f"{commit}:{SELF}"], capture_output=True)
    if blob.returncode != 0 or blob.stdout != here:
        raise Stop("this script is not the one committed at that commit")


def platform(uname, musl):
    p = PLATFORMS.get(uname)
    if p is None:
        raise Stop(f"no release build for {uname[0]} {uname[1]}")
    if musl:
        if p != "linux-x86_64":
            raise Stop("--musl is for Linux x86_64 only")
        p = "linux-x86_64-musl"
    return p


def posix_acl_lets_others_write(data, me):
    """Linux's system.posix_acl_access attribute: version 2, then 8-byte entries (tag,
    permissions, ID; little-endian). A write entry for another user or any group, or anything
    malformed, lets others write. As src/connect.rs reads it."""
    user, group, write = 0x02, 0x08, 0x02
    if len(data) < 4 or (len(data) - 4) % 8 or int.from_bytes(data[:4], "little") != 2:
        return True
    for i in range(4, len(data), 8):
        tag = int.from_bytes(data[i:i + 2], "little")
        perm = int.from_bytes(data[i + 2:i + 4], "little")
        ident = int.from_bytes(data[i + 4:i + 8], "little")
        if perm & write and ((tag == user and ident not in (me, 0)) or tag == group):
            return True
    return False


def mac_only_denies(path):
    """macOS: the folder's extended access-control list read through its descriptor, as
    src/storedir.rs (only_denies) reads it: no list is fine; otherwise every entry must be a
    deny, read to its last entry. Anything that cannot be read, or reads inconsistently, is
    not fine."""
    acl_type_extended, first, nxt, last_entry, deny = 0x100, 0, -1, -2, 2
    try:
        lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        lib.acl_get_fd_np.restype, lib.acl_get_fd_np.argtypes = ctypes.c_void_p, [ctypes.c_int, ctypes.c_int]
        lib.acl_get_entry.restype = ctypes.c_int
        lib.acl_get_entry.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_void_p)]
        lib.acl_get_tag_type.restype = ctypes.c_int
        lib.acl_get_tag_type.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_int)]
        lib.acl_free.restype, lib.acl_free.argtypes = ctypes.c_int, [ctypes.c_void_p]
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY)
    except (OSError, AttributeError):
        return False
    try:
        ctypes.set_errno(0)
        acl = lib.acl_get_fd_np(fd, acl_type_extended)
        if not acl:
            return ctypes.get_errno() == errno.ENOENT
        try:
            def get(which):
                entry = ctypes.c_void_p()
                ctypes.set_errno(0)
                r = lib.acl_get_entry(acl, which, ctypes.byref(entry))
                if r == 0 and entry.value:
                    return entry.value
                if r == -1 and ctypes.get_errno() == errno.EINVAL:
                    return None
                raise OSError("unreadable")
            last = get(last_entry)
            current = get(first)
            reached_last = last is None and current is None
            while current is not None:
                tag = ctypes.c_int(-1)
                if lib.acl_get_tag_type(ctypes.c_void_p(current), ctypes.byref(tag)) != 0 or tag.value != deny:
                    return False
                reached_last = current == last
                current = get(nxt)
                if reached_last and current is not None:
                    return False
            return reached_last
        except OSError:
            return False
        finally:
            lib.acl_free(ctypes.c_void_p(acl))
    finally:
        os.close(fd)


def others_may_write(path, me):
    if sys.platform.startswith("linux"):
        try:
            data = os.getxattr(path, "system.posix_acl_access", follow_symlinks=False)
        except OSError as exc:
            return exc.errno not in (errno.ENODATA, errno.EOPNOTSUPP)
        return posix_acl_lets_others_write(data, me)
    if sys.platform == "darwin":
        return not mac_only_denies(path)
    return True  # a platform whose access-control lists this cannot read: unsafe


def trusted_parent(dest, uid):
    """Every folder from / down to dest's parent: a real folder, owned by uid or root, that
    neither group nor others can write to (mode or access-control entry; a sticky shared
    folder is refused too). dest itself must not exist."""
    if (not os.path.isabs(dest) or os.path.normpath(dest) != dest or dest == "/" or dest.startswith("//")
            or any(ord(ch) < 32 or ord(ch) == 127 for ch in dest)):
        raise Stop(f"the destination must be a plain absolute path: {dest!r}")
    try:
        os.lstat(dest)
        raise Stop(f"{dest} exists already: move it away yourself, then run this again")
    except FileNotFoundError:
        pass
    except OSError as exc:
        raise Stop(f"{dest} cannot be checked ({exc.__class__.__name__})") from None
    parent = os.path.dirname(dest)
    path = "/"
    for part in [""] + parent.strip("/").split("/"):
        path = os.path.join(path, part) if part else "/"
        try:
            st = os.lstat(path)
        except OSError as exc:
            raise Stop(f"{path} cannot be checked ({exc.__class__.__name__})") from None
        if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):
            raise Stop(f"{path} is not a plain folder")
        if st.st_uid not in (0, uid):
            raise Stop(f"{path} belongs to someone else")
        if st.st_mode & 0o022:
            raise Stop(f"others can write to {path}: install somewhere only you can write")
        if others_may_write(path, uid):
            raise Stop(f"an access-control entry lets someone else write to {path}")
    return parent


def download(url, out):
    r = run(["curl", "-fsSL", "--proto", "=https", "--tlsv1.2", "-o", out, url])
    if r.returncode != 0:
        raise Stop(f"could not download {os.path.basename(out)}")


def checked_sum(sums_text, name):
    records = [m for line in sums_text.splitlines() if (m := RECORD_RE.fullmatch(line)) and m.group(2) == name]
    mentions = [line for line in sums_text.splitlines() if name in line]
    if len(records) != 1 or len(mentions) != 1:
        raise Stop(f"SHA256SUMS does not hold exactly one well-formed record for {name}")
    return records[0].group(1)


def provenance(archive, have, tag, commit, digest):
    if digest is not None:
        if have != digest:
            raise Stop("the archive does not match the digest the operator gave you")
        return "it matches the digest the operator gave you"
    if shutil.which("gh") is None or run(["gh", "auth", "status"]).returncode != 0:
        raise Stop("no provenance check is possible: sign in to the GitHub CLI (gh auth login), or get this "
                   "archive's SHA-256 from the operator and pass it with --digest")
    r = run(["gh", "attestation", "verify", archive, "--repo", REPO,
             "--cert-identity", f"https://github.com/{REPO}/.github/workflows/release.yml@refs/tags/{tag}",
             "--source-ref", f"refs/tags/{tag}", "--source-digest", commit, "--deny-self-hosted-runners"])
    if r.returncode != 0:
        raise Stop(f"the build provenance attestation did not verify for {tag} at {commit}: do not use it")
    return f"it was built by the release workflow at {tag}, from {commit}"


def write_members(archive, into):
    """Exactly the two expected regular files, written by this script, nothing else."""
    try:
        with tarfile.open(archive, mode="r:") as t:
            members = t.getmembers()
            if sorted(m.name for m in members) != sorted(MEMBERS):
                raise Stop("the archive does not hold exactly agent-inbox and THIRD-PARTY-NOTICES")
            for m in members:
                if not m.isreg() or m.size > MAX_MEMBER:
                    raise Stop(f"{m.name} in the archive is not a regular file of a sane size")
            os.mkdir(into, 0o700)
            for m in members:
                data = t.extractfile(m).read()
                fd = os.open(os.path.join(into, m.name), os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                             MEMBERS[m.name])
                with os.fdopen(fd, "wb") as f:
                    f.write(data)
                os.chmod(os.path.join(into, m.name), MEMBERS[m.name])
    except (tarfile.TarError, OSError) as exc:
        raise Stop(f"the archive could not be read ({exc.__class__.__name__})") from None


def smoke(program):
    r = run([program, "--help"])
    first = r.stdout.splitlines()[0] if r.stdout else ""
    if r.returncode != 0 or first != "Usage: agent-inbox setup":
        raise Stop("the program did not answer as expected")


def rename_noreplace(src, dst):
    """One exclusive, atomic rename: it fails if dst exists (Linux renameat2 with
    RENAME_NOREPLACE, macOS renamex_np with RENAME_EXCL). If neither call is there, it refuses
    rather than rename in a way that could replace something."""
    libc = ctypes.CDLL(None, use_errno=True)
    s_, d_ = os.fsencode(src), os.fsencode(dst)
    ctypes.set_errno(0)
    if sys.platform.startswith("linux") and hasattr(libc, "renameat2"):
        libc.renameat2.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
        r = libc.renameat2(-100, s_, -100, d_, 1)          # AT_FDCWD, RENAME_NOREPLACE
    elif sys.platform == "darwin" and hasattr(libc, "renamex_np"):
        libc.renamex_np.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
        r = libc.renamex_np(s_, d_, 0x4)                   # RENAME_EXCL
    else:
        raise Stop("this system offers no rename that cannot replace: nothing was installed")
    if r != 0:
        e = ctypes.get_errno()
        if e in (errno.EEXIST, errno.ENOTEMPTY):
            raise Stop(f"{dst} appeared while installing: nothing was replaced")
        raise Stop(f"the program could not be placed at {dst} ({errno.errorcode.get(e, e)})")


def publish(staged, dest):
    """The finished staging folder becomes the destination in one exclusive rename: there is
    never an empty or partial destination, and an existing one is never replaced."""
    rename_noreplace(staged, dest)


def main(argv):
    try:
        tag, commit, musl, digest = parse(argv)
        repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        check_clone(repo, tag, commit)
        p = platform((os.uname().sysname, os.uname().machine), musl)
        name = f"agent-inbox-{tag}-{p}.tar"
        dest = os.environ.get("AIP_INSTALL_DIR") or os.path.join(os.path.expanduser("~"), "aip")
        parent = trusted_parent(dest, os.getuid())
        stage = tempfile.mkdtemp(prefix=".aip-install-", dir=parent)
        try:
            os.chmod(stage, 0o700)
            url = f"https://github.com/{REPO}/releases/download/{tag}"
            archive, sums = os.path.join(stage, name), os.path.join(stage, "SHA256SUMS")
            download(f"{url}/{name}", archive)
            download(f"{url}/SHA256SUMS", sums)
            with open(sums, encoding="utf-8", errors="replace") as f:
                want = checked_sum(f.read(), name)
            with open(archive, "rb") as f:
                have = hashlib.sha256(f.read()).hexdigest()
            if have != want:
                raise Stop(f"{name} does not match its SHA256SUMS record")
            print(f"install: {name}: {provenance(archive, have, tag, commit, digest)}")
            staged = os.path.join(stage, "aip")
            write_members(archive, staged)
            smoke(os.path.join(staged, "agent-inbox"))
            publish(staged, dest)
        finally:
            shutil.rmtree(stage, ignore_errors=True)
    except Stop as exc:
        print(f"install: stopped: {exc}", file=sys.stderr)
        return 1
    program = shlex.quote(os.path.join(dest, "agent-inbox"))
    print(f"install: done: {os.path.join(dest, 'agent-inbox')}")
    print("Check it by its exact path:")
    print(f"  {program} --help")
    print("Then, in each terminal where you use it:")
    print(f"  export PATH={shlex.quote(dest)}:\"$PATH\"")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
