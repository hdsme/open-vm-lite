#!/usr/bin/env python3
"""Rebuild the pinned offline Debian guest without root, KVM, or Docker."""
import argparse
import hashlib
import json
import pathlib
import shutil
import struct
import subprocess
import tempfile
import uuid

ROOT = pathlib.Path(__file__).resolve().parents[1]
GUEST = ROOT / "guest"
CHUNK = 4 * 1024 * 1024

def run(*args):
    subprocess.run([str(x) for x in args], check=True)

def digest(path, algo):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, algo).hexdigest()

def fetch(url, expected, algo, destination, cached=None):
    if cached and cached.is_file() and digest(cached, algo) == expected:
        shutil.copyfile(cached, destination)
    else:
        run("curl", "--fail", "--location", "--retry", "3", "--connect-timeout", "20",
            "--max-time", "900", "--output", destination, url)
    if digest(destination, algo) != expected:
        raise RuntimeError(f"{algo} mismatch: {destination.name}")

def root_partition(raw):
    # Debian's pinned GPT image has a single x86-64 Linux root partition.
    root_type = uuid.UUID("4f68bce3-e8cd-4db1-96e7-fbcaf984b709")
    with raw.open("rb") as f:
        f.seek(512)
        header = f.read(512)
        if header[:8] != b"EFI PART":
            raise RuntimeError("expected GPT")
        table, count, entry_size = struct.unpack_from("<QII", header, 72)
        if not (1 <= count <= 1024 and 128 <= entry_size <= 4096):
            raise RuntimeError("unexpected GPT layout")
        f.seek(table * 512)
        found = []
        for _ in range(count):
            entry = f.read(entry_size)
            if uuid.UUID(bytes_le=entry[:16]) == root_type:
                first, last = struct.unpack_from("<QQ", entry, 32)
                if first > last or (last + 1) * 512 > raw.stat().st_size:
                    raise RuntimeError("invalid partition extent")
                found.append((first * 512, (last - first + 1) * 512))
        if len(found) != 1:
            raise RuntimeError("expected exactly one Linux root partition")
        return found[0]

def copy_extent(source, destination, offset, size, *, insert=False):
    with source.open("rb") as src, destination.open("r+b" if insert else "wb") as dst:
        (dst if insert else src).seek(offset)
        remaining = size
        while remaining:
            data = src.read(min(CHUNK, remaining))
            if not data:
                raise RuntimeError("unexpected end of partition")
            dst.write(data)
            remaining -= len(data)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--cached-image", type=pathlib.Path)
    parser.add_argument("--cached-packages", type=pathlib.Path)
    args = parser.parse_args()
    output = args.output.resolve()
    if output.exists():
        raise SystemExit(f"Refusing to overwrite {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    source = json.loads((GUEST / "debian12-source.json").read_text())
    packages = json.loads((GUEST / "debian12-packages.json").read_text())
    with tempfile.TemporaryDirectory(prefix="open-vm-lite-") as directory:
        work = pathlib.Path(directory)
        qcow = work / "debian.qcow2"
        raw = work / "debian.raw"
        ext = work / "root.ext4"
        fetch(source["url"], source["sha512"], "sha512", qcow, args.cached_image)
        run("qemu-img", "check", "-f", "qcow2", qcow)
        run("qemu-img", "convert", "-m", "1", "-f", "qcow2", "-O", "raw", qcow, raw)
        offset, size = root_partition(raw)
        copy_extent(raw, ext, offset, size)
        entries = [
            (GUEST / "firstboot.sh", "/usr/local/share/codesandbox/firstboot.sh", "0100755"),
            (GUEST / "codesandbox-firstboot.service", "/etc/systemd/system/codesandbox-firstboot.service", "0100644"),
            (GUEST / "cloud-final-override.conf", "/etc/systemd/system/cloud-final.service.d/10-codesandbox.conf", "0100644"),
            (GUEST / "90-sandbox.cfg", "/etc/cloud/cloud.cfg.d/90-sandbox.cfg", "0100644"),
            (GUEST / "debian12-packages.json", "/usr/local/share/codesandbox/packages/manifest.json", "0100644"),
        ]
        for package in packages:
            name = package["file"]
            if pathlib.Path(name).name != name or not name.endswith(".deb"):
                raise RuntimeError("invalid package filename")
            path = work / name
            cache = args.cached_packages / name if args.cached_packages else None
            fetch(package["url"], package["sha256"], "sha256", path, cache)
            if path.stat().st_size != package["size"]:
                raise RuntimeError("package size mismatch")
            entries.append((path, "/usr/local/share/codesandbox/packages/" + name, "0100644"))
        commands = ["mkdir /usr/local/share/codesandbox", "mkdir /usr/local/share/codesandbox/packages",
                    "mkdir /etc/systemd/system/cloud-final.service.d"]
        for i, (src, dst, mode) in enumerate(entries):
            # Copy to a safe filename so repository paths with spaces cannot affect debugfs parsing.
            staged = work / f"staged-{i}"
            shutil.copyfile(src, staged)
            commands.extend([f"write {staged} {dst}", f"set_inode_field {dst} uid 0",
                             f"set_inode_field {dst} gid 0", f"set_inode_field {dst} mode {mode}"])
        batch = work / "debugfs.txt"
        batch.write_text("\n".join(commands) + "\n")
        run("debugfs", "-w", "-f", batch, ext)
        for i, (src, dst, _) in enumerate(entries):
            check = work / f"verify-{i}"
            run("debugfs", "-R", f"dump {dst} {check}", ext)
            if digest(src, "sha256") != digest(check, "sha256"):
                raise RuntimeError(f"staged file mismatch: {dst}")
        run("e2fsck", "-fn", ext)
        copy_extent(ext, raw, offset, size, insert=True)
        temporary = work / "debian12.vhdx"
        run("qemu-img", "convert", "-m", "1", "-f", "raw", "-O", "vhdx",
            "-o", "subformat=dynamic,block_size=2097152", raw, temporary)
        run("qemu-img", "compare", "-f", "raw", "-F", "vhdx", raw, temporary)
        if temporary.stat().st_size >= 2 * 1024**3:
            raise RuntimeError("image exceeds GitHub release asset limit")
        shutil.move(temporary, output)
    output.with_suffix(".vhdx.sha256").write_text(f"{digest(output, 'sha256')}  {output.name}\n")
    print(f"Verified guest image: {output}")

if __name__ == "__main__":
    main()
