#!/usr/bin/env python3
import argparse
import hashlib
import json
import struct
import subprocess
import tempfile
import zipfile
from pathlib import Path


def varint(value):
    encoded = bytearray()
    while value > 0x7F:
        encoded.append((value & 0x7F) | 0x80)
        value >>= 7
    encoded.append(value)
    return bytes(encoded)


def bytes_field(number, value):
    return varint((number << 3) | 2) + varint(len(value)) + value


def build(source, key, output):
    manifest = json.loads((source / "manifest.json").read_text())
    with tempfile.TemporaryDirectory() as temporary:
        temporary = Path(temporary)
        archive_path = temporary / "extension.zip"
        with zipfile.ZipFile(archive_path, "w", zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(source.rglob("*")):
                if path.is_file():
                    archive.write(path, path.relative_to(source).as_posix())
        archive = archive_path.read_bytes()

        public_key_path = temporary / "public-key.der"
        subprocess.run(
            [
                "openssl",
                "pkey",
                "-in",
                str(key),
                "-pubout",
                "-outform",
                "DER",
                "-out",
                str(public_key_path),
            ],
            check=True,
        )
        public_key = public_key_path.read_bytes()
        extension_hash = hashlib.sha256(public_key).digest()[:16]
        extension_id = "".join(
            chr(ord("a") + nibble)
            for byte in extension_hash
            for nibble in (byte >> 4, byte & 0x0F)
        )

        signed_header_data = bytes_field(1, extension_hash)
        signature_input = (
            b"CRX3 SignedData\0"
            + struct.pack("<I", len(signed_header_data))
            + signed_header_data
            + archive
        )
        signature_input_path = temporary / "signature-input"
        signature_path = temporary / "signature"
        signature_input_path.write_bytes(signature_input)
        subprocess.run(
            [
                "openssl",
                "dgst",
                "-sha256",
                "-sign",
                str(key),
                "-out",
                str(signature_path),
                str(signature_input_path),
            ],
            check=True,
        )

        proof = bytes_field(1, public_key) + bytes_field(2, signature_path.read_bytes())
        header = bytes_field(2, proof) + bytes_field(10000, signed_header_data)
        output.write_bytes(
            b"Cr24" + struct.pack("<II", 3, len(header)) + header + archive
        )
        output.chmod(0o644)
    return extension_id, manifest["version"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--key", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    extension_id, version = build(args.source, args.key, args.output)
    print(f"{extension_id} {version}")


if __name__ == "__main__":
    main()
