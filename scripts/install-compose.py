#!/usr/bin/env python3
"""Composes one release's installer from the inert template scripts/install.sh (Decision 016),
and prints the two pasted commands for the release notes. Run it on the release's four exact
archives, as published:

    python3 -I scripts/install-compose.py <tag> <commit> <receipts> <folder with the four archives> <output file>

1. The tag is vMAJOR.MINOR.PATCH, or vMAJOR.MINOR.PATCH-rc.N for a release candidate (a
   pre-release, served from an unlisted path until its release), and the commit 40 lowercase
   hex digits.
2. <receipts> holds the four archives' SHA-256 as the tag's release run recorded them in its
   build log (the release notes' receipts), in sha256sum's form, one "<sha256>  <archive name>"
   line per archive and nothing else. Each archive must have exactly that digest: the shape
   checks below say what an archive holds, the receipts say it is the reviewed build's.
3. Each archive, agent-inbox-<tag>-<platform>.tar for the four platforms, is a regular file
   (not a link) of at most 1 GiB, read whole, its length a multiple of 512, and its raw records
   are read strictly, before anything else uses it: plain
   POSIX ustar headers with valid checksums; exactly two members, the regular files
   agent-inbox and THIRD-PARTY-NOTICES, each once, by those exact names (no prefix, no link
   name, type '0'); no hard links, symbolic links, folders or extension records (pax 'x'/'g',
   GNU 'L'/'K'); and nothing after the two members but the zero blocks that end the archive.
   So the installer, which pins these bytes, only ever gives tar an archive already shown to
   hold exactly those two plain files, from the reviewed build. The digest pinned is that of
   the very bytes checked, and so are the two members' digests, taken from those same records:
   the installer passes them to the program's self-install, which compares the bytes it copies.
4. The template's pin lines are each replaced once; the output is created new (never
   overwritten), and must hold no placeholder.
5. It prints the four archives' SHA-256, the installer's own SHA-256, and the pasted command
   for a Mac and for Linux. Before either publication (the installer on the site, the command
   in the release notes), the release checks the published installer's bytes against that
   SHA-256, and the command in the notes against this output.
"""
import hashlib
import os
import re
import stat
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
# A release (vX.Y.Z) or a release candidate (vX.Y.Z-rc.N), published as a pre-release.
TAG_RE = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?")
COMMIT_RE = re.compile(r"[0-9a-f]{40}")
PLATFORMS = {"macos-arm64": "SHA256_MACOS_ARM64", "linux-x86_64": "SHA256_LINUX_X86_64",
             "linux-aarch64": "SHA256_LINUX_AARCH64", "linux-x86_64-musl": "SHA256_LINUX_X86_64_MUSL"}
MEMBERS = ("agent-inbox", "THIRD-PARTY-NOTICES")
MAX_MEMBER = 256 << 20
MAX_ARCHIVE = 1 << 30
BLOCK = 512
# One receipt line; the name must then be exactly one of this tag's four archive names.
RECEIPT_RE = re.compile(r"([0-9a-f]{64})  (\S+)")
# '=https' is quoted: in zsh (the Mac's default shell) a word starting with '=' is replaced by
# the path of the command it names, so an unquoted =https stops the line before curl runs.
# The pasted command keeps the installer in memory: it downloads it into a shell variable,
# checks the SHA-256 of exactly those bytes, and runs exactly those bytes, so there is no file
# to swap between the check and the run, and no folder to trust or clean up. (A command
# substitution drops trailing newlines and printf adds one back, so the composed installer must
# end with exactly one newline; compose() checks that.) PATH is set in the person's shell only
# after the subshell succeeded.
COMMAND = ('( s=$(curl -q --proto \'=https\' --proto-redir \'=https\' -fsSL https://agentinboxprotocol.com/install-{tag}) '
           '&& [ "$(printf \'%s\\n\' "$s" | {tool} | cut -c 1-64)" = {sha} ] '
           '|| {{ echo \'agent-inbox install: the installer did not download, or does not match its SHA-256. '
           'Nothing was run. [installer]\' >&2; exit 1; }}; sh -c "$s" aip-install ) '
           '&& export PATH="$HOME/aip:$PATH"')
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
    """Exactly two plain ustar members, agent-inbox and THIRD-PARTY-NOTICES, then the end.
    Returns each member's SHA-256, of the exact bytes its record holds."""
    seen, off, digests = [], 0, {}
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
        digests[name] = hashlib.sha256(data[off + BLOCK:off + BLOCK + size]).hexdigest()
        off += BLOCK + -(-size // BLOCK) * BLOCK
        if off > len(data):
            raise Stop(f"{label}: {name} runs past the end of the archive")
    end = data[off:]
    if len(end) < 2 * BLOCK or end.strip(b"\0"):
        raise Stop(f"{label}: the archive does not end with zero blocks only")
    if sorted(seen) != sorted(MEMBERS):
        raise Stop(f"{label}: the archive does not hold exactly agent-inbox and THIRD-PARTY-NOTICES")
    return digests


def receipts(path, tag):
    with open(path, encoding="ascii", errors="strict") as f:
        lines = f.read().splitlines()
    names = {f"agent-inbox-{tag}-{p}.tar" for p in PLATFORMS}
    found = {}
    for line in lines:
        m = RECEIPT_RE.fullmatch(line)
        if not m or m.group(2) not in names or m.group(2) in found:
            raise Stop(f"the receipts hold a line that is not one archive's record: {line[:80]!r}")
        found[m.group(2)] = m.group(1)
    if set(found) != names:
        raise Stop("the receipts do not hold exactly the four archives' records")
    return found


def compose(tag, commit, receipts_path, folder, out):
    if not TAG_RE.fullmatch(tag) or tag == "v0.0.0":
        raise Stop("the tag must be vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-rc.N")
    if not COMMIT_RE.fullmatch(commit) or commit == "0" * 40:
        raise Stop("the commit must be 40 lowercase hex digits")
    try:
        expected = receipts(receipts_path, tag)
    except (OSError, UnicodeError) as exc:
        raise Stop(f"the receipts cannot be read ({exc.__class__.__name__})") from None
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
            data = f.read(MAX_ARCHIVE + 1)
        if len(data) > MAX_ARCHIVE:
            raise Stop(f"{name} is larger than {MAX_ARCHIVE} bytes")
        if len(data) % BLOCK:
            raise Stop(f"{name}'s length is not a whole number of 512-byte blocks")
        digest = hashlib.sha256(data).hexdigest()
        if digest != expected[name]:
            raise Stop(f"{name} does not match the release run's receipt")
        members = check_archive(data, name)
        pins[key] = sums[name] = digest
        pins[f"{key}_PROGRAM"] = members["agent-inbox"]
        pins[f"{key}_NOTICES"] = members["THIRD-PARTY-NOTICES"]
    text = (HERE / "install.sh").read_text(encoding="utf-8")
    for key, value in pins.items():
        text, n = re.subn(rf"^{key}='(?:v0\.0\.0|0+)'$", f"{key}='{value}'", text, flags=re.M)
        if n != 1:
            raise Stop(f"the template does not hold exactly one placeholder {key} line")
    if re.search(r"^(?:TAG|COMMIT|SHA256_\w+)='(?:v0\.0\.0|0+)'$", text, flags=re.M):
        raise Stop("a placeholder is left in the composed installer")
    body = text.encode("utf-8")
    if not body.endswith(b"\n") or body.endswith(b"\n\n") or b"\0" in body:
        raise Stop("the composed installer must end with exactly one newline and hold no NUL byte")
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
    if len(argv) != 5:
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
