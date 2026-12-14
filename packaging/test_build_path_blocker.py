import hashlib
import importlib.util
import io
import json
import struct
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BUILDER_PATH = ROOT / "packaging" / "build-path-blocker.py"
SPEC = importlib.util.spec_from_file_location("build_path_blocker", BUILDER_PATH)
BUILDER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(BUILDER)


def read_varint(data, offset):
    value = 0
    shift = 0
    while True:
        byte = data[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if byte < 0x80:
            return value, offset
        shift += 7


def read_bytes_fields(data):
    fields = {}
    offset = 0
    while offset < len(data):
        tag, offset = read_varint(data, offset)
        number, wire_type = tag >> 3, tag & 7
        if wire_type != 2:
            raise AssertionError(f"unexpected protobuf wire type {wire_type}")
        length, offset = read_varint(data, offset)
        fields.setdefault(number, []).append(data[offset : offset + length])
        offset += length
    return fields


class PathBlockerPackageTest(unittest.TestCase):
    def test_crx3_signature_and_extension_id(self):
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            key = temporary / "key.pem"
            crx = temporary / "path-blocker.crx"
            subprocess.run(
                ["openssl", "genrsa", "-out", str(key), "2048"],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )

            extension_id, version = BUILDER.build(
                ROOT / "extension" / "path-blocker", key, crx
            )
            package = crx.read_bytes()
            self.assertEqual(package[:4], b"Cr24")
            crx_version, header_size = struct.unpack_from("<II", package, 4)
            self.assertEqual(crx_version, 3)
            header = package[12 : 12 + header_size]
            archive = package[12 + header_size :]
            header_fields = read_bytes_fields(header)
            proof_fields = read_bytes_fields(header_fields[2][0])
            public_key = proof_fields[1][0]
            signature = proof_fields[2][0]
            signed_header_data = header_fields[10000][0]
            self.assertEqual(
                read_bytes_fields(signed_header_data)[1][0],
                hashlib.sha256(public_key).digest()[:16],
            )
            self.assertEqual(
                extension_id,
                "".join(
                    chr(ord("a") + nibble)
                    for byte in hashlib.sha256(public_key).digest()[:16]
                    for nibble in (byte >> 4, byte & 0x0F)
                ),
            )

            public_key_der = temporary / "public-key.der"
            public_key_pem = temporary / "public-key.pem"
            signature_path = temporary / "signature"
            signed_data_path = temporary / "signed-data"
            public_key_der.write_bytes(public_key)
            signature_path.write_bytes(signature)
            signed_data_path.write_bytes(
                b"CRX3 SignedData\0"
                + struct.pack("<I", len(signed_header_data))
                + signed_header_data
                + archive
            )
            subprocess.run(
                [
                    "openssl",
                    "pkey",
                    "-pubin",
                    "-inform",
                    "DER",
                    "-in",
                    str(public_key_der),
                    "-out",
                    str(public_key_pem),
                ],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            verification = subprocess.run(
                [
                    "openssl",
                    "dgst",
                    "-sha256",
                    "-verify",
                    str(public_key_pem),
                    "-signature",
                    str(signature_path),
                    str(signed_data_path),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn("Verified OK", verification.stdout)
            with zipfile.ZipFile(io.BytesIO(archive)) as archive_file:
                manifest = json.loads(archive_file.read("manifest.json"))
            self.assertEqual(version, manifest["version"])


if __name__ == "__main__":
    unittest.main()
