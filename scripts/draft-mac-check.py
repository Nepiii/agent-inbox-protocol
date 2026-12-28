"""The draft's Mac program, on a hosted Mac (docs/release-procedure.md, step 7).

The release workflow's last job runs this, for a version tag only, after the draft release was
made. It gets the bytes that the release job read back from the draft, by asset ID, and what the
build job said of them. It checks, in this order, and stops at the first thing that is not so:

1. this machine is a Mac with Apple silicon, and nothing here is translated;
2. the archive's SHA-256 is the one its build job printed, and the one line for it in the
   draft's SHA256SUMS says the same. Nothing is unpacked before that;
3. the archive holds exactly THIRD-PARTY-NOTICES (644) and agent-inbox (755), two plain files;
4. the program is a program for arm64 only;
5. from a new private folder, with an empty home and a time limit, `--help` and `--help --json`
   both succeed, and the second is strict JSON that names this program, macOS and the version
   that Cargo.toml has at the tagged commit, which must be the tag's.

What this shows: this program starts on a hosted Mac, which it names. It does not show the public
installer, a download with a browser, every Mac, or setup.

The archive is read once: the bytes whose SHA-256 was compared are the bytes that are unpacked.

With `--tag` it only checks that the tag has a form this check knows, vX.Y.Z or vX.Y.Z-rc.N, and
is Cargo.toml's version. The workflow's plan job runs that before anything is built for a tag.

Usage: python3 -I scripts/draft-mac-check.py <folder with the two files> <tag> <build SHA-256> <Cargo.toml>
       python3 -I scripts/draft-mac-check.py --tag <tag> <Cargo.toml>
"""
import hashlib
import io
import json
import os
import pathlib
import platform
import re
import struct
import subprocess
import sys
import tarfile
import tempfile

TAG = re.compile(r"v([0-9]+\.[0-9]+\.[0-9]+)(-rc\.[0-9]+)?")
DIGEST = re.compile("[0-9a-f]{64}")
MEMBERS = (("THIRD-PARTY-NOTICES", 0o644), ("agent-inbox", 0o755))
LARGEST = 200 * 1024 * 1024  # bytes, of the archive and of each file in it
SECONDS = 60
MACH_O_64, ARM64, EXECUTE = 0xFEEDFACF, 0x0100000C, 2


class Wrong(Exception):
    """The check failed, and why."""


def host():
    """The system, the architecture, whether this process is translated, and the version."""
    translated = subprocess.run(["/usr/sbin/sysctl", "-in", "sysctl.proc_translated"],
                                capture_output=True, text=True, timeout=SECONDS).stdout.strip()
    return platform.system(), platform.machine(), translated == "1", platform.mac_ver()[0]


def read(path, what):
    if path.is_symlink() or not path.is_file():
        raise Wrong(f"{what} is missing, or not a plain file")
    if path.stat().st_size > LARGEST:
        raise Wrong(f"{what} is too large")
    return path.read_bytes()


def listed(sums, name):
    """The digest of `name` in SHA256SUMS: every line well formed, and one line for it."""
    try:
        lines = sums.decode("ascii").split("\n")
    except UnicodeDecodeError:
        raise Wrong("SHA256SUMS is not plain text")
    if lines.pop() != "":
        raise Wrong("SHA256SUMS does not end with a line end")
    found = []
    for line in lines:
        match = re.fullmatch("([0-9a-f]{64})  ([A-Za-z0-9._-]+)", line)
        if not match:
            raise Wrong("SHA256SUMS has a line of another form")
        if match[2] == name:
            found.append(match[1])
    if len(found) != 1:
        raise Wrong(f"SHA256SUMS has {len(found)} lines for {name}, not one")
    return found[0]


def version_for(tag, cargo):
    """Cargo.toml's version, which must be the tag's; a candidate (-rc.N) has the final one's."""
    match = TAG.fullmatch(tag)
    if not match:
        raise Wrong("the tag is not vX.Y.Z or vX.Y.Z-rc.N")
    package = re.search(r"^\[package\]\n((?:(?!\[).*\n)*)", cargo, re.M)
    versions = re.findall(r'^version = "([^"]*)"$', package[1], re.M) if package else []
    if versions != [match[1]]:
        raise Wrong(f"Cargo.toml's version is {versions}, and the tag is {tag}")
    return match[1]


def unpack(archive, into):
    """Writes the archive's two files, and only them, into a new private folder. `archive`: its bytes."""
    held = []
    try:
        with tarfile.open(fileobj=io.BytesIO(archive), mode="r:") as tar:
            for member in tar:
                if len(held) == len(MEMBERS):
                    raise Wrong("the archive holds more than two entries")
                name, mode = MEMBERS[len(held)]
                if member.name != name or member.type != tarfile.REGTYPE or member.mode != mode or member.pax_headers:
                    raise Wrong(f"the archive's entry {len(held) + 1} is not {name}, a plain file with mode {mode:o}")
                if member.size > LARGEST:
                    raise Wrong(f"{name} is too large")
                held.append((name, mode, tar.extractfile(member).read()))
    except tarfile.TarError:
        raise Wrong("the archive cannot be read")
    if len(held) != len(MEMBERS):
        raise Wrong(f"the archive holds {len(held)} entries, not two")
    for name, mode, data in held:
        with os.fdopen(os.open(into / name, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
            out.write(data)
        os.chmod(into / name, mode)
    return held[1][2]


def arm64_only(program):
    if len(program) < 16:
        raise Wrong("the program is too short")
    magic, cpu, _, kind = struct.unpack("<4I", program[:16])
    if (magic, cpu, kind) != (MACH_O_64, ARM64, EXECUTE):
        raise Wrong("the program is not a Mac program for arm64 only")


def run(program, words, home):
    """What the program prints: by its path, with an empty home and nothing of this job's."""
    try:
        done = subprocess.run([str(program), *words], cwd=home, stdin=subprocess.DEVNULL, capture_output=True,
                              timeout=SECONDS, env={"HOME": str(home), "PATH": "/usr/bin:/bin", "LANG": "en_US.UTF-8"})
    except subprocess.TimeoutExpired:
        raise Wrong(f"{' '.join(words)} did not end in {SECONDS} seconds")
    except OSError as e:
        raise Wrong(f"the program does not start ({e.strerror})")
    if done.returncode != 0:
        raise Wrong(f"{' '.join(words)} ended with {done.returncode}")
    return done.stdout


def once(pairs):
    record = dict(pairs)
    if len(record) != len(pairs):
        raise ValueError("a key twice")
    return record


def no_constant(name):
    raise ValueError(name)


def described(output, version):
    try:
        said = json.loads(output.decode("utf-8"), object_pairs_hook=once, parse_constant=no_constant)
    except ValueError:
        raise Wrong("--help --json is not strict JSON")
    if not isinstance(said, dict):
        raise Wrong("--help --json is not one object")
    for key, want in (("program", "agent-inbox"), ("platform", "macos"), ("version", version)):
        if said.get(key) != want:
            raise Wrong(f"--help --json says {key} {said.get(key)!r}, not {want!r}")


def check(folder, tag, built, cargo, machine, start=run):
    system, arch, translated, release = machine
    if system != "Darwin" or arch != "arm64" or translated:
        raise Wrong(f"this is not a Mac running arm64 natively ({system} {arch})")
    version = version_for(tag, cargo)
    if not DIGEST.fullmatch(built):
        raise Wrong("the build job's SHA-256 is not one")
    name = f"agent-inbox-{tag}-macos-arm64.tar"
    archive = read(folder / name, name)
    actual = hashlib.sha256(archive).hexdigest()
    if actual != built:
        raise Wrong(f"{name} from the draft is not what its build job made")
    if listed(read(folder / "SHA256SUMS", "SHA256SUMS"), name) != actual:
        raise Wrong(f"SHA256SUMS says another SHA-256 for {name}")
    with tempfile.TemporaryDirectory(prefix="aip-draft-check.") as private:  # mode 700
        files, home = pathlib.Path(private, "files"), pathlib.Path(private, "home")
        files.mkdir(0o700)
        home.mkdir(0o700)
        arm64_only(unpack(archive, files))
        program = files / "agent-inbox"
        if b"agent-inbox" not in start(program, ["--help"], home):
            raise Wrong("--help does not name the program")
        described(start(program, ["--help", "--json"], home), version)
    return [f"{name} sha256: {actual}",
            f"on hosted macOS {release} {arch}: the program from the draft starts and says version {version}"]


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "--tag":
        try:
            version_for(sys.argv[2], read(pathlib.Path(sys.argv[3]), "Cargo.toml").decode("utf-8"))
        except Wrong as why:
            sys.exit(f"{why}; refusing")
        return
    if len(sys.argv) != 5:
        sys.exit(__doc__.rsplit("\n\n", 1)[1])
    try:
        cargo = read(pathlib.Path(sys.argv[4]), "Cargo.toml").decode("utf-8")
        for line in check(pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3], cargo, host()):
            print(line)
    except Wrong as why:
        sys.exit(f"draft check: {why}. Do not publish this draft.")


if __name__ == "__main__":
    main()
