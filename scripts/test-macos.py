#!/usr/bin/env python3
"""Check a built macOS release ZIP without extracting it to disk."""

import hashlib
import os
import plistlib
import re
import stat
import struct
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BUNDLE = "kbd53.app"
ARCHIVE_RE = re.compile(
    r"^kbd53-(?P<version>\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?)-macos-(?P<arch>universal|arm64|x86_64)\.zip$"
)

BINARIES = (
    f"{BUNDLE}/Contents/MacOS/kbd53-ui",
    f"{BUNDLE}/Contents/MacOS/kbd53",
)
MAIN_EXEC = BINARIES[0]
INFO_PLIST = f"{BUNDLE}/Contents/Info.plist"
CODE_RESOURCES = f"{BUNDLE}/Contents/_CodeSignature/CodeResources"
ICON_FILE = f"{BUNDLE}/Contents/Resources/kbd53.icns"
LICENSE_FILE = f"{BUNDLE}/Contents/Resources/LICENSE"
NOTICES_FILE = f"{BUNDLE}/Contents/Resources/THIRD-PARTY-NOTICES"
BUNDLE_ID = "io.github.kbd53.ui"
DICT_FILES = tuple(
    f"{BUNDLE}/Contents/Resources/dicts/{lang}/{name}"
    for lang in ("en", "ru")
    for name in ("index.dic", "index.aff", "license")
)
REQUIRED_FILES = (
    CODE_RESOURCES,
    INFO_PLIST,
    *BINARIES,
    ICON_FILE,
    LICENSE_FILE,
    NOTICES_FILE,
    *DICT_FILES,
)
SCAN_FILES = (*BINARIES, INFO_PLIST, LICENSE_FILE, NOTICES_FILE)
FORBIDDEN_NAMES = frozenset({".DS_Store", ".git", ".env", "KBDSwitcher.c"})

# Mach-O constants.
MH_MAGIC_64 = 0xFEEDFACF
FAT_MAGIC = 0xCAFEBABE
FAT_MAGIC_64 = 0xCAFEBABF
CPU_TYPE_X86_64 = 0x01000007
CPU_TYPE_ARM64 = 0x0100000C
CPU_TYPES = {
    CPU_TYPE_X86_64: "x86_64",
    CPU_TYPE_ARM64: "arm64",
}
MH_EXECUTE = 2

LC_LOAD_DYLIB = 0x0C
LC_CODE_SIGNATURE = 0x1D
LC_LAZY_LOAD_DYLIB = 0x20
LC_VERSION_MIN_MACOSX = 0x24
LC_BUILD_VERSION = 0x32
LC_RPATH = 0x8000001C
LC_LOAD_WEAK_DYLIB = 0x80000018
LC_REEXPORT_DYLIB = 0x8000001F
LC_LOAD_UPWARD_DYLIB = 0x80000023
DYLIB_COMMANDS = frozenset({
    LC_LOAD_DYLIB,
    LC_LOAD_WEAK_DYLIB,
    LC_REEXPORT_DYLIB,
    LC_LAZY_LOAD_DYLIB,
    LC_LOAD_UPWARD_DYLIB,
})
PLATFORM_MACOS = 1
CSMAGIC_EMBEDDED_SIGNATURE = 0xFADE0CC0
CSMAGIC_CODEDIRECTORY = 0xFADE0C02
CSMAGIC_REQUIREMENTS = 0xFADE0C01
CSMAGIC_ENTITLEMENTS = 0xFADE7171
CSMAGIC_DER_ENTITLEMENTS = 0xFADE7172
CSSLOT_CODEDIRECTORY = 0
CSSLOT_INFOSLOT = 1
CSSLOT_REQUIREMENTS = 2
CSSLOT_RESOURCEDIR = 3
CSSLOT_ENTITLEMENTS = 5
CSSLOT_DER_ENTITLEMENTS = 7
CSSLOT_ALT_CD_START = 0x1000
CSSLOT_ALT_CD_END = 0x1005
CS_HASHTYPE_SHA256 = 2
SHA256_SIZE = 32
ZERO_SHA256 = b"\x00" * SHA256_SIZE
REQ_CDHASH_RE = re.compile(r'cdhash H"([0-9a-fA-F]{40})"')

ALLOWED_DYLIB_PREFIXES = ("/usr/lib/", "/System/Library/Frameworks/")
REQUIRED_DYLIB = "/usr/lib/libSystem.B.dylib"
MAX_MIN_MACOS = (12, 0, 0)

PERSONAL_PATH_RES = (
    re.compile(rb"(?<![A-Za-z0-9._/-])(?:/home/|/Users/)[A-Za-z0-9._-]+/"),
    re.compile(rb"[A-Za-z]:\\Users\\"),
)


def fail(message):
    raise ValueError(message)


def parse_version(text):
    parts = text.split(".")
    if not 1 <= len(parts) <= 3 or not all(part.isdigit() for part in parts):
        fail(f"invalid version string: {text!r}")
    nums = [int(part) for part in parts]
    while len(nums) < 3:
        nums.append(0)
    return tuple(nums)


def unpack_packed_version(raw):
    return ((raw >> 16) & 0xFFFF, (raw >> 8) & 0xFF, raw & 0xFF)


def check_zip_entries(zf):
    bad = zf.testzip()
    if bad is not None:
        fail(f"corrupt ZIP member: {bad}")

    entries = {}
    for info in zf.infolist():
        name = info.filename
        if not name:
            fail("ZIP contains an empty entry name")
        if name in entries:
            fail(f"ZIP contains duplicate entry: {name}")
        if "\x00" in name or "\\" in name:
            fail(f"unsafe ZIP entry name: {name!r}")
        if name.startswith("/") or re.match(r"^[A-Za-z]:", name):
            fail(f"absolute path in ZIP: {name}")

        stripped = name[:-1] if name.endswith("/") else name
        parts = stripped.split("/")
        if any(part in ("", ".", "..") for part in parts):
            fail(f"unsafe path segment in ZIP: {name}")
        if parts[0] != BUNDLE:
            fail(f"unexpected entry outside {BUNDLE}/: {name}")
        for part in parts:
            if part in FORBIDDEN_NAMES:
                fail(f"forbidden file in ZIP: {name}")

        mode = info.external_attr >> 16
        file_type = stat.S_IFMT(mode)
        if stat.S_ISLNK(mode):
            fail(f"symlink is not allowed in ZIP: {name}")
        if file_type not in (0, stat.S_IFREG, stat.S_IFDIR):
            fail(f"special file is not allowed in ZIP: {name} (mode {oct(mode)})")
        if info.is_dir() and file_type == stat.S_IFREG:
            fail(f"directory entry has regular-file mode: {name}")
        if not info.is_dir() and file_type == stat.S_IFDIR:
            fail(f"file entry has directory mode: {name}")

        entries[name] = info

    for path in REQUIRED_FILES:
        info = entries.get(path)
        if info is None or info.is_dir():
            fail(f"missing required file: {path}")
        if info.file_size <= 0:
            fail(f"required file is empty: {path}")

    return entries


def check_executable_mode(path, info):
    if info.create_system != 3:
        fail(f"{path}: expected Unix ZIP metadata (create_system=3, got {info.create_system})")
    mode = info.external_attr >> 16
    if not stat.S_ISREG(mode):
        fail(f"{path}: expected regular file mode, got {oct(mode)}")
    if not (mode & 0o100):
        fail(f"{path}: missing owner executable bit (mode {oct(mode)})")
    if mode & 0o002:
        fail(f"{path}: must not be world-writable (mode {oct(mode)})")


def check_no_elf(zf, entries):
    for name, info in entries.items():
        if info.is_dir():
            continue
        with zf.open(info, "r") as stream:
            if stream.read(4) == b"\x7fELF":
                fail(f"ELF binary is not allowed in macOS bundle: {name}")


def check_info_plist(data, expected_version):
    try:
        plist = plistlib.loads(data)
    except Exception as error:
        fail(f"{INFO_PLIST}: invalid plist: {error}")
    if not isinstance(plist, dict):
        fail(f"{INFO_PLIST}: root element must be a dictionary")

    locales = {p.stem for p in (ROOT / "crates/kbd53-i18n/locales").glob("*.toml")}
    if not {"de", "en", "ru"} <= locales:
        fail("Missing a required interface catalog")
    expected = {
        "CFBundleIdentifier": BUNDLE_ID,
        "CFBundleDevelopmentRegion": "en",
        "CFBundleLocalizations": sorted(locales),
        "LSMinimumSystemVersion": "12.0",
        "CFBundleExecutable": "kbd53-ui",
        "LSUIElement": True,
        "CFBundleShortVersionString": expected_version,
        "CFBundleVersion": expected_version,
    }
    for key, value in expected.items():
        actual = plist.get(key)
        if type(actual) is not type(value) or actual != value:
            fail(f"{INFO_PLIST}: expected {key}={value!r}, got {actual!r}")

    if "CFBundlePackageType" in plist and plist["CFBundlePackageType"] != "APPL":
        fail(f"{INFO_PLIST}: expected CFBundlePackageType='APPL', got {plist['CFBundlePackageType']!r}")
    if "CFBundleIconFile" in plist and plist["CFBundleIconFile"] not in ("kbd53", "kbd53.icns"):
        fail(f"{INFO_PLIST}: unexpected CFBundleIconFile={plist['CFBundleIconFile']!r}")
    for key in ("CFBundleName", "CFBundleDisplayName"):
        if key in plist and (not isinstance(plist[key], str) or not plist[key].strip()):
            fail(f"{INFO_PLIST}: {key} must be a non-empty string")


def check_resources(zf, expected_version):
    check_info_plist(zf.read(INFO_PLIST), expected_version)

    icns = zf.read(ICON_FILE)
    if len(icns) < 8 or not icns.startswith(b"icns"):
        fail(f"{ICON_FILE}: invalid ICNS header")

    try:
        license_text = zf.read(LICENSE_FILE).decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"{LICENSE_FILE}: invalid UTF-8: {error}")
    if "SPDX-License-Identifier: LicenseRef-MITNC-1.0" not in license_text:
        fail(f"{LICENSE_FILE}: missing MITNC-1.0 SPDX identifier")

    try:
        notices_text = zf.read(NOTICES_FILE).decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"{NOTICES_FILE}: invalid UTF-8: {error}")
    if not notices_text.strip():
        fail(f"{NOTICES_FILE}: file is empty")
    if "The Inter Project Authors" not in notices_text:
        fail(f"{NOTICES_FILE}: missing Inter font notice")


def read_cstring(buf, start, end):
    if start < 0 or start >= end or end > len(buf):
        fail("out-of-bounds string offset in Mach-O load command")
    nul = buf.find(b"\x00", start, end)
    if nul == -1:
        fail("unterminated string in Mach-O load command")
    try:
        return buf[start:nul].decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"non-UTF-8 string in Mach-O load command: {error}")


def safe_rel_path(rel):
    if not isinstance(rel, str) or not rel or "\x00" in rel or "\\" in rel:
        fail(f"{CODE_RESOURCES}: unsafe relative path {rel!r}")
    if rel.startswith("/") or re.match(r"^[A-Za-z]:", rel):
        fail(f"{CODE_RESOURCES}: absolute path is not allowed: {rel}")
    parts = rel.split("/")
    if any(part in ("", ".", "..") for part in parts):
        fail(f"{CODE_RESOURCES}: unsafe path segment: {rel}")
    return f"{BUNDLE}/Contents/{rel}"


def verify_code_signature(path, arch, slice_data, dataoff, datasize, info_plist_bytes,
                          code_resources_bytes, is_main_exec):
    label = f"{path} ({arch})"
    if datasize < 12 or dataoff + datasize > len(slice_data):
        fail(f"{label}: invalid LC_CODE_SIGNATURE bounds")
    sig_blob = slice_data[dataoff:dataoff + datasize]
    smagic, slen, scount = struct.unpack_from(">III", sig_blob, 0)
    if smagic != CSMAGIC_EMBEDDED_SIGNATURE:
        fail(f"{label}: invalid code signature magic 0x{smagic:08x}")
    if slen < 12 or slen > datasize or 12 + scount * 8 > slen:
        fail(f"{label}: invalid SuperBlob length or index count")

    blobs = {}
    for idx in range(scount):
        btype, boff = struct.unpack_from(">II", sig_blob, 12 + idx * 8)
        if btype in blobs:
            fail(f"{label}: duplicate SuperBlob slot 0x{btype:x}")
        if boff + 8 > slen:
            fail(f"{label}: SuperBlob slot 0x{btype:x} header out of bounds")
        bmagic, blen = struct.unpack_from(">II", sig_blob, boff)
        if blen < 8 or boff + blen > slen:
            fail(f"{label}: SuperBlob slot 0x{btype:x} length out of bounds")
        blobs[btype] = (bmagic, sig_blob[boff:boff + blen])

    primary = blobs.get(CSSLOT_CODEDIRECTORY)
    if primary is None or primary[0] != CSMAGIC_CODEDIRECTORY:
        fail(f"{label}: missing primary CodeDirectory blob")

    cd_blobs = [primary[1]]
    for slot in range(CSSLOT_ALT_CD_START, CSSLOT_ALT_CD_END):
        entry = blobs.get(slot)
        if entry is not None and entry[0] == CSMAGIC_CODEDIRECTORY:
            cd_blobs.append(entry[1])

    sha256_cds = []
    for cd in cd_blobs:
        if len(cd) < 44:
            fail(f"{label}: truncated CodeDirectory header")
        hash_type = cd[37]
        if hash_type == CS_HASHTYPE_SHA256:
            sha256_cds.append(cd)
    if not sha256_cds:
        fail(f"{label}: missing SHA-256 CodeDirectory")

    info_sha256 = hashlib.sha256(info_plist_bytes).digest()
    cr_sha256 = (
        hashlib.sha256(code_resources_bytes).digest()
        if code_resources_bytes is not None
        else None
    )
    verified_pages = 0
    cdhashes = []
    for cd in sha256_cds:
        (
            _magic, cd_len, version, _flags, hash_off, ident_off,
            n_special, n_code, code_limit, hash_size, hash_type, _platform, page_shift, _spare2,
        ) = struct.unpack_from(">IIIIIIIIIBBBBI", cd, 0)
        if cd_len != len(cd):
            fail(f"{label}: CodeDirectory length mismatch ({cd_len} != {len(cd)})")
        if version < 0x20000:
            fail(f"{label}: unsupported CodeDirectory version 0x{version:x}")
        if hash_type != CS_HASHTYPE_SHA256 or hash_size != SHA256_SIZE:
            fail(f"{label}: expected SHA-256 (32-byte) hashes, got type={hash_type} size={hash_size}")
        if version >= 0x20100 and len(cd) >= 48:
            (scatter_off,) = struct.unpack_from(">I", cd, 44)
            if scatter_off != 0:
                fail(f"{label}: unsupported non-zero CodeDirectory scatterOffset")
        limit = code_limit
        if version >= 0x20300 and len(cd) >= 64:
            (code_limit64,) = struct.unpack_from(">Q", cd, 56)
            if code_limit64:
                limit = code_limit64
        if limit <= 0 or limit != dataoff:
            fail(f"{label}: CodeDirectory codeLimit ({limit}) != LC_CODE_SIGNATURE offset ({dataoff})")

        if page_shift == 0:
            page_size = limit
            expected_pages = 1
        else:
            if page_shift > 20:
                fail(f"{label}: unsupported CodeDirectory pageSize shift {page_shift}")
            page_size = 1 << page_shift
            expected_pages = (limit + page_size - 1) // page_size
        if n_code != expected_pages:
            fail(f"{label}: CodeDirectory nCodeSlots ({n_code}) != expected ({expected_pages})")

        if hash_off < n_special * hash_size or hash_off + n_code * hash_size > len(cd):
            fail(f"{label}: CodeDirectory hash slots out of bounds")

        ident = read_cstring(cd, ident_off, len(cd))
        if not ident:
            fail(f"{label}: empty CodeDirectory identifier")
        if is_main_exec and code_resources_bytes is not None and ident != BUNDLE_ID:
            fail(f"{label}: CodeDirectory identifier {ident!r} != {BUNDLE_ID!r}")

        for page in range(n_code):
            start = page * page_size
            end = min(start + page_size, limit)
            actual = hashlib.sha256(slice_data[start:end]).digest()
            slot_off = hash_off + page * SHA256_SIZE
            expected = cd[slot_off:slot_off + SHA256_SIZE]
            if actual != expected:
                fail(f"{label}: CodeDirectory page {page} SHA-256 mismatch")

        def special_slot(slot_num):
            if n_special < slot_num:
                return None
            off = hash_off - slot_num * SHA256_SIZE
            return cd[off:off + SHA256_SIZE]

        # Special slot -1: Info.plist
        s_info = special_slot(CSSLOT_INFOSLOT)
        if is_main_exec and code_resources_bytes is not None:
            if s_info is None or s_info == ZERO_SHA256:
                fail(f"{label}: missing Info.plist special slot (-1)")
        if s_info is not None and s_info != ZERO_SHA256 and s_info != info_sha256:
            fail(f"{label}: Info.plist special slot (-1) SHA-256 mismatch")

        # Special slot -2: Requirements
        s_req = special_slot(CSSLOT_REQUIREMENTS)
        req_blob = blobs.get(CSSLOT_REQUIREMENTS)
        if s_req is not None and s_req != ZERO_SHA256:
            if req_blob is None or req_blob[0] != CSMAGIC_REQUIREMENTS:
                fail(f"{label}: special slot (-2) set but requirements blob is missing")
            if s_req != hashlib.sha256(req_blob[1]).digest():
                fail(f"{label}: requirements special slot (-2) SHA-256 mismatch")
        elif req_blob is not None and s_req is not None:
            if s_req != hashlib.sha256(req_blob[1]).digest():
                fail(f"{label}: requirements blob does not match special slot (-2)")

        # Special slot -3: _CodeSignature/CodeResources
        s_res = special_slot(CSSLOT_RESOURCEDIR)
        if is_main_exec and code_resources_bytes is not None:
            if s_res is None or s_res == ZERO_SHA256:
                fail(f"{label}: missing CodeResources special slot (-3)")
        if s_res is not None and s_res != ZERO_SHA256:
            if cr_sha256 is None:
                fail(f"{label}: CodeResources special slot (-3) set but {CODE_RESOURCES} is missing")
            if s_res != cr_sha256:
                fail(f"{label}: CodeResources special slot (-3) SHA-256 mismatch")

        # Special slots -5 / -7: entitlements, if sealed.
        for slot_num, expected_magic, name in (
            (CSSLOT_ENTITLEMENTS, CSMAGIC_ENTITLEMENTS, "entitlements"),
            (CSSLOT_DER_ENTITLEMENTS, CSMAGIC_DER_ENTITLEMENTS, "DER entitlements"),
        ):
            s_ent = special_slot(slot_num)
            if s_ent is not None and s_ent != ZERO_SHA256:
                ent_blob = blobs.get(slot_num)
                if ent_blob is None or ent_blob[0] != expected_magic:
                    fail(f"{label}: special slot (-{slot_num}) set but {name} blob is missing")
                if s_ent != hashlib.sha256(ent_blob[1]).digest():
                    fail(f"{label}: {name} special slot (-{slot_num}) SHA-256 mismatch")

        verified_pages = n_code
        cdhashes.append(hashlib.sha256(cd).digest()[:20])

    return verified_pages, cdhashes[0]


def check_code_resources(zf, entries, data, binary_cdhashes):
    try:
        plist = plistlib.loads(data)
    except Exception as error:
        fail(f"{CODE_RESOURCES}: invalid plist: {error}")
    if not isinstance(plist, dict):
        fail(f"{CODE_RESOURCES}: root element must be a dictionary")

    files_count = 0
    if "files" in plist:
        files = plist["files"]
        if not isinstance(files, dict):
            fail(f"{CODE_RESOURCES}: 'files' must be a dictionary")
        for rel, val in files.items():
            full_path = safe_rel_path(rel)
            if isinstance(val, dict):
                digest = val.get("hash")
                optional = bool(val.get("optional", False))
            else:
                digest = val
                optional = False
            info = entries.get(full_path)
            if info is None or info.is_dir():
                if optional:
                    continue
                fail(f"{CODE_RESOURCES}: missing resource listed in files: {rel}")
            if not isinstance(digest, bytes) or len(digest) != 20:
                fail(f"{CODE_RESOURCES}: invalid SHA-1 digest in files for {rel}")
            if hashlib.sha1(zf.read(full_path)).digest() != digest:
                fail(f"{CODE_RESOURCES}: files SHA-1 mismatch for {rel}")
            files_count += 1

    files2 = plist.get("files2")
    if not isinstance(files2, dict) or not files2:
        fail(f"{CODE_RESOURCES}: 'files2' must be a non-empty dictionary")

    sealed_paths = set()
    nested_code_count = 0
    for rel, entry in files2.items():
        if not isinstance(entry, dict):
            fail(f"{CODE_RESOURCES}: files2 entry for {rel!r} must be a dictionary")
        full_path = safe_rel_path(rel)
        optional = bool(entry.get("optional", False))
        info = entries.get(full_path)
        if info is None or info.is_dir():
            if optional:
                continue
            fail(f"{CODE_RESOURCES}: missing entry listed in files2: {rel}")

        checked = False
        if "hash2" in entry:
            digest = entry["hash2"]
            if not isinstance(digest, bytes) or len(digest) != 32:
                fail(f"{CODE_RESOURCES}: invalid SHA-256 hash2 in files2 for {rel}")
            if hashlib.sha256(zf.read(full_path)).digest() != digest:
                fail(f"{CODE_RESOURCES}: files2 SHA-256 mismatch for {rel}")
            checked = True
        if "hash" in entry:
            digest = entry["hash"]
            if not isinstance(digest, bytes) or len(digest) != 20:
                fail(f"{CODE_RESOURCES}: invalid SHA-1 hash in files2 for {rel}")
            if hashlib.sha1(zf.read(full_path)).digest() != digest:
                fail(f"{CODE_RESOURCES}: files2 SHA-1 mismatch for {rel}")
            checked = True
        if "cdhash" in entry:
            expected_cdhash = entry["cdhash"]
            if not isinstance(expected_cdhash, bytes) or len(expected_cdhash) != 20:
                fail(f"{CODE_RESOURCES}: invalid cdhash in files2 for {rel}")
            actual_cdhashes = binary_cdhashes.get(full_path)
            if not actual_cdhashes:
                fail(f"{CODE_RESOURCES}: nested code {rel} has no verified CodeDirectory hash")
            if expected_cdhash not in actual_cdhashes:
                fail(f"{CODE_RESOURCES}: files2 cdhash mismatch for {rel}")
            if "requirement" in entry:
                req = entry["requirement"]
                if not isinstance(req, str):
                    fail(f"{CODE_RESOURCES}: invalid requirement in files2 for {rel}")
                req_hashes = {bytes.fromhex(h) for h in REQ_CDHASH_RE.findall(req)}
                if not req_hashes or req_hashes != set(actual_cdhashes):
                    fail(f"{CODE_RESOURCES}: files2 requirement cdhash set mismatch for {rel}")
            nested_code_count += 1
            checked = True
        if not checked:
            fail(f"{CODE_RESOURCES}: files2 entry for {rel} has no hash or cdhash")
        sealed_paths.add(full_path)

    exempt = {INFO_PLIST, CODE_RESOURCES, MAIN_EXEC}
    for name, info in entries.items():
        if info.is_dir() or name in exempt:
            continue
        if name not in sealed_paths:
            fail(f"{CODE_RESOURCES}: unsealed file in bundle: {name}")

    return files_count, len(sealed_paths), nested_code_count


def parse_macho_slice(path, data, expected_arch, info_plist_bytes, code_resources_bytes,
                      is_main_exec):
    if data[:4] == b"\x7fELF":
        fail(f"{path}: ELF binary found instead of Mach-O")
    if len(data) < 32:
        fail(f"{path}: truncated Mach-O 64-bit header")
    magic, cputype, _cpusubtype, filetype, ncmds, sizeofcmds, _flags, _reserved = (
        struct.unpack_from("<IIIIIIII", data, 0)
    )
    if magic != MH_MAGIC_64:
        fail(f"{path}: unsupported Mach-O magic 0x{magic:08x}")
    arch = CPU_TYPES.get(cputype)
    if arch is None:
        fail(f"{path}: unsupported Mach-O CPU type 0x{cputype:08x}")
    if expected_arch is not None and arch != expected_arch:
        fail(f"{path}: fat slice CPU mismatch ({arch} != {expected_arch})")
    if filetype != MH_EXECUTE:
        fail(f"{path} ({arch}): expected MH_EXECUTE (2), got {filetype}")

    cmds_end = 32 + sizeofcmds
    if cmds_end > len(data):
        fail(f"{path} ({arch}): load commands exceed slice bounds")

    dylibs = []
    has_minos = False
    sig_pages = 0
    cdhash = None
    pos = 32
    for _ in range(ncmds):
        if pos + 8 > cmds_end:
            fail(f"{path} ({arch}): truncated load command header")
        cmd, cmdsize = struct.unpack_from("<II", data, pos)
        if cmdsize < 8 or pos + cmdsize > cmds_end:
            fail(f"{path} ({arch}): invalid load command size {cmdsize} at offset {pos}")

        if cmd in DYLIB_COMMANDS:
            if cmdsize < 24:
                fail(f"{path} ({arch}): truncated dylib load command")
            (name_offset,) = struct.unpack_from("<I", data, pos + 8)
            dylib = read_cstring(data, pos + name_offset, pos + cmdsize)
            if not dylib.startswith(ALLOWED_DYLIB_PREFIXES):
                fail(f"{path} ({arch}): disallowed dylib dependency: {dylib}")
            dylibs.append(dylib)
        elif cmd == LC_RPATH:
            fail(f"{path} ({arch}): unexpected LC_RPATH entry")
        elif cmd == LC_BUILD_VERSION:
            if cmdsize < 24:
                fail(f"{path} ({arch}): truncated LC_BUILD_VERSION command")
            platform, minos_raw = struct.unpack_from("<II", data, pos + 8)
            if platform != PLATFORM_MACOS:
                fail(f"{path} ({arch}): expected PLATFORM_MACOS (1), got {platform}")
            minos = unpack_packed_version(minos_raw)
            if minos > MAX_MIN_MACOS:
                fail(
                    f"{path} ({arch}): minOS {'.'.join(map(str, minos))} exceeds "
                    f"{'.'.join(map(str, MAX_MIN_MACOS))}"
                )
            has_minos = True
        elif cmd == LC_VERSION_MIN_MACOSX:
            if cmdsize < 16:
                fail(f"{path} ({arch}): truncated LC_VERSION_MIN_MACOSX command")
            (minos_raw,) = struct.unpack_from("<I", data, pos + 8)
            minos = unpack_packed_version(minos_raw)
            if minos > MAX_MIN_MACOS:
                fail(
                    f"{path} ({arch}): minOS {'.'.join(map(str, minos))} exceeds "
                    f"{'.'.join(map(str, MAX_MIN_MACOS))}"
                )
            has_minos = True
        elif cmd == LC_CODE_SIGNATURE:
            if cmdsize < 16:
                fail(f"{path} ({arch}): truncated LC_CODE_SIGNATURE command")
            if cdhash is not None:
                fail(f"{path} ({arch}): duplicate LC_CODE_SIGNATURE command")
            dataoff, datasize = struct.unpack_from("<II", data, pos + 8)
            sig_pages, cdhash = verify_code_signature(
                path, arch, data, dataoff, datasize,
                info_plist_bytes, code_resources_bytes, is_main_exec,
            )

        pos += cmdsize

    if pos != cmds_end:
        fail(f"{path} ({arch}): load command bytes do not match sizeofcmds")
    if REQUIRED_DYLIB not in dylibs:
        fail(f"{path} ({arch}): missing {REQUIRED_DYLIB}")
    if not has_minos:
        fail(f"{path} ({arch}): missing macOS minimum version load command")
    if (arch == "arm64" or (is_main_exec and code_resources_bytes is not None)) and cdhash is None:
        fail(f"{path} ({arch}): missing embedded code signature")

    return arch, dylibs, sig_pages, cdhash


def check_macho(path, data, expected_arch, info_plist_bytes, code_resources_bytes, is_main_exec):
    if data[:4] == b"\x7fELF":
        fail(f"{path}: ELF binary found instead of Mach-O")
    if len(data) < 8:
        fail(f"{path}: binary is too short")

    magic_be = struct.unpack_from(">I", data, 0)[0]
    if magic_be in (FAT_MAGIC, FAT_MAGIC_64):
        if expected_arch != "universal":
            fail(f"{path}: expected thin {expected_arch} Mach-O, found fat binary")
        (nfat_arch,) = struct.unpack_from(">I", data, 4)
        if not 1 <= nfat_arch <= 16:
            fail(f"{path}: invalid fat slice count: {nfat_arch}")

        entry_size = 20 if magic_be == FAT_MAGIC else 32
        header_end = 8 + nfat_arch * entry_size
        if header_end > len(data):
            fail(f"{path}: truncated fat header")

        ranges = []
        arches = []
        summaries = []
        for idx in range(nfat_arch):
            off = 8 + idx * entry_size
            if magic_be == FAT_MAGIC:
                cputype, _cpusubtype, slice_off, slice_size, _align = struct.unpack_from(
                    ">IIIII", data, off
                )
            else:
                cputype, _cpusubtype, slice_off, slice_size, _align, _reserved = struct.unpack_from(
                    ">IIQQII", data, off
                )
            slice_arch = CPU_TYPES.get(cputype)
            if slice_arch is None:
                fail(f"{path}: unsupported fat slice CPU type 0x{cputype:08x}")
            if slice_off < header_end or slice_off + slice_size > len(data):
                fail(f"{path} ({slice_arch}): fat slice out of bounds")
            slice_end = slice_off + slice_size
            for prev_start, prev_end in ranges:
                if slice_off < prev_end and prev_start < slice_end:
                    fail(f"{path}: overlapping fat slices")
            ranges.append((slice_off, slice_end))
            if slice_arch in arches:
                fail(f"{path}: duplicate fat slice for {slice_arch}")
            arches.append(slice_arch)

            arch, dylibs, pages, cdhash = parse_macho_slice(
                path, data[slice_off:slice_end], slice_arch,
                info_plist_bytes, code_resources_bytes, is_main_exec,
            )
            summaries.append((arch, len(dylibs), pages, cdhash))

        if set(arches) != {"arm64", "x86_64"}:
            fail(f"{path}: universal binary must contain arm64 and x86_64, got {sorted(arches)}")
        return "fat", summaries

    if expected_arch == "universal":
        fail(f"{path}: expected universal fat Mach-O, found thin binary")
    arch, dylibs, pages, cdhash = parse_macho_slice(
        path, data, None, info_plist_bytes, code_resources_bytes, is_main_exec,
    )
    if arch != expected_arch:
        fail(f"{path}: expected {expected_arch} Mach-O, got {arch}")
    return "thin", [(arch, len(dylibs), pages, cdhash)]


def check_personal_paths(zf):
    home = os.environ.get("HOME", "")
    literal_needles = []
    if len(home) > 1:
        literal_needles.append((home.rstrip("/") + "/").encode("utf-8"))
    repo_str = str(ROOT)
    if len(repo_str) > 1:
        literal_needles.append(repo_str.encode("utf-8"))

    for name in SCAN_FILES:
        data = zf.read(name)
        for pattern in PERSONAL_PATH_RES:
            match = pattern.search(data)
            if match:
                sample = match.group(0).decode("utf-8", errors="replace")
                fail(f"{name}: found personal path {sample!r}")
        for needle in literal_needles:
            if needle in data:
                sample = needle.decode("utf-8", errors="replace")
                fail(f"{name}: found local build path {sample!r}")


def verify_archive(zip_path):
    if not zip_path.is_file():
        fail(f"archive not found: {zip_path}")
    match = ARCHIVE_RE.match(zip_path.name)
    if not match:
        fail(
            "unexpected archive name "
            f"{zip_path.name!r} (expected kbd53-<version>-macos-universal|arm64|x86_64.zip)"
        )
    version = match.group("version")
    expected_arch = match.group("arch")

    with zipfile.ZipFile(zip_path, "r") as zf:
        entries = check_zip_entries(zf)
        check_no_elf(zf, entries)
        print(f"PASS ZIP safety, CRC integrity and {BUNDLE} layout ({len(entries)} entries)")

        check_resources(zf, version)
        print(f"PASS Info.plist ({version}), interface languages, icon, license, notices and dictionaries")

        info_plist_bytes = zf.read(INFO_PLIST)
        code_resources_bytes = zf.read(CODE_RESOURCES)
        binary_cdhashes = {}
        for binary in BINARIES:
            check_executable_mode(binary, entries[binary])
            kind, summaries = check_macho(
                binary,
                zf.read(binary),
                expected_arch,
                info_plist_bytes,
                code_resources_bytes,
                is_main_exec=(binary == MAIN_EXEC),
            )
            if summaries and all(cdhash is not None for *_rest, cdhash in summaries):
                binary_cdhashes[binary] = [cdhash for *_rest, cdhash in summaries]
            desc = ", ".join(
                f"{arch} ({ndylibs} sys dylibs, "
                f"{f'signed {pages} SHA-256 pages' if cdhash is not None else 'unsigned'})"
                for arch, ndylibs, pages, cdhash in summaries
            )
            print(f"PASS {binary}: {kind} Mach-O [{desc}]")

        if code_resources_bytes is not None:
            files_n, files2_n, nested_n = check_code_resources(
                zf, entries, code_resources_bytes, binary_cdhashes
            )
            print(
                f"PASS {CODE_RESOURCES}: {files_n} files (SHA-1), "
                f"{files2_n} files2 (SHA-256/{nested_n} nested cdhash)"
            )

        check_personal_paths(zf)
        print("PASS no ELF binaries, third-party dylibs or personal build paths")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {Path(sys.argv[0]).name} <path-to-macos-zip>", file=sys.stderr)
        return 2
    try:
        verify_archive(Path(sys.argv[1]))
    except (OSError, zipfile.BadZipFile, struct.error, ValueError) as error:
        print(f"FAIL {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
