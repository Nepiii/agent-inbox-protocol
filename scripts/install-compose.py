#!/usr/bin/env python3
"""Composes one release's installer from the inert template scripts/install.sh (Decision 016),
and prints the two pasted commands for the release notes. Run it on the release's four exact
archives, as published:

    python3 -I scripts/install-compose.py <tag> <commit> <folder with the four archives> <output file>

1. The tag is vMAJOR.MINOR.PATCH and the commit 40 lowercase hex digits.
2. Each archive, agent-inbox-<tag>-<platform>.tar for the four platforms, is a regular file
   (not a link), and its raw records are read strictly, before anything else uses it: plain
   POSIX ustar headers with valid checksums; exactly two members, the regular files
   agent-inbox and THIRD-PARTY-NOTICES, each once, by those exact names (no prefix, no link
   name, type '0'); no hard links, symbolic links, folders or extension records (pax 'x'/'g',
   GNU 'L'/'K'); and nothing after the two members but the zero blocks that end the archive.
   So the installer, which pins these bytes, only ever gives tar an archive already shown to
   hold exactly those two plain files.
3. The template's pin lines are each replaced once; the output is created new (never
   overwritten), and must hold no placeholder.
4. It prints the four archives' SHA-256, to compare with the release build log, the
   installer's own SHA-256, and the pasted command for a Mac and for Linux.
"""
import hashlib
import os
import re
import stat
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
TAG_RE = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
COMMIT_RE = re.compile(r"[0-9a-f]{40}")
PLATFORMS = {"macos-arm64": "SHA256_MACOS_ARM64", "linux-x86_64": "SHA256_LINUX_X86_64",
             "linux-aarch64": "SHA256_LINUX_AARCH64", "linux-x86_64-musl": "SHA256_LINUX_X86_64_MUSL"}
MEMBERS = ("agent-inbox", "THIRD-PARTY-NOTICES")
MAX_MEMBER = 256 << 20
BLOCK = 512
COMMAND = ('d=$(mktemp -d) && {{ curl -q --proto =https --proto-redir =https -fsSL '
           'https://agentinboxprotocol.com/install-{tag} -o "$d/i" && echo "{sha}  $d/i" | {tool} -c - >/dev/null '
           '&& sh "$d/i"; s=$?; rm -rf "$d"; [ "$s" = 0 ]; }} && export PATH="$HOME/aip:$PATH"')
TOOLS = {"Mac": "shasum -a 256", "Linux": "sha256sum"}


class Stop(Exception):
    pass


def octal(field, what):
    text = field.rstrip(b"\0 ")
    if not text or not re.fullmatch(rb"[0-7]+", text) or b"\0" in field[:len(text)]:
        raise Stop(f"{what} is not a plain octal number")
    return int(text, 8)


def nul_padded(field, what):
    """The text before the first NUL, with only NULs after it."""
    text, _, rest = field.partition(b"\0")
    if rest.strip(b"\0"):
        raise Stop(f"{what} has bytes after its end")
    return text


def check_archive(data, label):
    """Exactly two plain ustar members, agent-inbox and THIRD-PARTY-NOTICES, then the end."""
    seen, off = [], 0
    while True:
        block = data[off:off + BLOCK]
        if len(block) < BLOCK:
            raise Stop(f"{label}: the archive ends inside a header")
        if block == b"\0" * BLOCK:
            break
        stored = octal(block[148:156], f"{label}: a header checksum")
        if stored != sum(block[:148]) + 32 * 8 + sum(block[156:]):
            raise Stop(f"{label}: a header's checksum does not match")
        if block[257:263] != b"ustar\0" or block[263:265] != b"00":
            raise Stop(f"{label}: a header is not plain POSIX ustar")
        if block[156:157] != b"0":
            raise Stop(f"{label}: a member is not a regular file (type {block[156:157]!r})")
        if block[157:257].strip(b"\0") or block[345:500].strip(b"\0"):
            raise Stop(f"{label}: a member has a link name or a name prefix")
        name = nul_padded(block[0:100], f"{label}: a member's name").decode("ascii", "replace")
        if name not in MEMBERS or name in seen:
            raise Stop(f"{label}: an unexpected member {name!r}")
        size = octal(block[124:136], f"{label}: {name}'s size")
        if size > MAX_MEMBER:
            raise Stop(f"{label}: {name} is too large")
        seen.append(name)
        off += BLOCK + -(-size // BLOCK) * BLOCK
        if off > len(data):
            raise Stop(f"{label}: {name} runs past the end of the archive")
    end = data[off:]
    if len(end) < 2 * BLOCK or end.strip(b"\0"):
        raise Stop(f"{label}: the archive does not end with zero blocks only")
    if sorted(seen) != sorted(MEMBERS):
        raise Stop(f"{label}: the archive does not hold exactly agent-inbox and THIRD-PARTY-NOTICES")


def compose(tag, commit, folder, out):
    if not TAG_RE.fullmatch(tag) or tag == "v0.0.0":
        raise Stop("the tag must be vMAJOR.MINOR.PATCH")
    if not COMMIT_RE.fullmatch(commit) or commit == "0" * 40:
        raise Stop("the commit must be 40 lowercase hex digits")
    pins = {"TAG": tag, "COMMIT": commit}
    sums = {}
    for platform, key in PLATFORMS.items():
        name = f"agent-inbox-{tag}-{platform}.tar"
        path = os.path.join(folder, name)
        try:
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        except OSError as exc:
            raise Stop(f"{name}: cannot be opened as a plain file ({exc.__class__.__name__})") from None
        with os.fdopen(fd, "rb") as f:
            if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
                raise Stop(f"{name} is not a regular file")
            data = f.read(4 * MAX_MEMBER)
        check_archive(data, name)
        pins[key] = sums[name] = hashlib.sha256(data).hexdigest()
    text = (HERE / "install.sh").read_text(encoding="utf-8")
    for key, value in pins.items():
        text, n = re.subn(rf"^{key}='(?:v0\.0\.0|0+)'$", f"{key}='{value}'", text, flags=re.M)
        if n != 1:
            raise Stop(f"the template does not hold exactly one placeholder {key} line")
    if re.search(r"^(?:TAG|COMMIT|SHA256_\w+)='(?:v0\.0\.0|0+)'$", text, flags=re.M):
        raise Stop("a placeholder is left in the composed installer")
    body = text.encode("utf-8")
    try:
        fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o644)
    except FileExistsError:
        raise Stop(f"{out} exists already") from None
    with os.fdopen(fd, "wb") as f:
        f.write(body)
    installer = hashlib.sha256(body).hexdigest()
    lines = [f"archive {name} sha256 {digest}" for name, digest in sums.items()]
    lines.append(f"installer install-{tag} sha256 {installer}")
    for system, tool in TOOLS.items():
        lines.append(f"command {system}: {COMMAND.format(tag=tag, sha=installer, tool=tool)}")
    return lines


def main(argv):
    if len(argv) != 4:
        print(__doc__.split("\n\n")[1].strip(), file=sys.stderr)
        return 2
    try:
        for line in compose(*argv):
            print(line)
    except Stop as exc:
        print(f"install-compose: stopped: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
