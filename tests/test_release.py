"""Exercise the release gate and GitHub requests without network access."""

import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import plistlib
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import publish
from workspace_version import workspace_version


class PackageVersionTest(unittest.TestCase):
    def test_reads_workspace_version_even_when_another_version_comes_first(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp) / "Cargo.toml"
            manifest.write_text(
                '[workspace.dependencies.serde]\nversion = "1"\n'
                "[workspace.package]\nversion = '1.2.3'\n", encoding="utf-8"
            )
            self.assertEqual(workspace_version(manifest), "1.2.3")

    def test_both_mac_versions_must_match_the_archive(self):
        info = runpy.run_path(SCRIPTS / "package-macos.py")["app_info"]("1.2.3")
        check = runpy.run_path(SCRIPTS / "test-macos.py")["check_info_plist"]
        check(plistlib.dumps(info), "1.2.3")
        for key in ("CFBundleVersion", "CFBundleShortVersionString"):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, key):
                check(plistlib.dumps({**info, key: "1.2.2"}), "1.2.3")


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name) / "dist"
        self.directory.mkdir()
        self.notes = Path(tmp.name) / "releases"
        self.notes.mkdir()
        (self.notes / "1.2.3.md").write_text("Release highlights", encoding="utf-8")
        self.enterContext(patch.object(publish, "NOTES_DIR", self.notes))
        self.names = {
            "kbd53_1.2.3_amd64.deb", "kbd53-1.2.3-source.tar.gz", "kbd53-1.2.3-linux-x86_64.tar.gz",
            "kbd53-1.2.3-macos-arm64.dmg", "kbd53-1.2.3-macos-arm64.zip",
            "kbd53-1.2.3-macos-universal.dmg", "kbd53-1.2.3-macos-universal.zip",
        }
        for name in self.names:
            (self.directory / name).write_bytes(name.encode())
        self.commit = self.head = "a" * 40
        self.refs = []
        self.release = None
        self.writes = []
        self.corrupt = False
        self.edit_notes = False
        self.advance = False
        self.enterContext(patch.dict(os.environ, GH_TOKEN="test"))
        self.enterContext(patch.object(publish, "urlopen", self.request))

    def request(self, req, timeout):
        self.assertEqual(req.get_header("Authorization"), "Bearer test")
        prefix = "/repos/pkg-tool/kbsw/"
        self.assertTrue(req.selector.startswith(prefix))
        path = req.selector[len(prefix):]
        if req.method != "GET":
            self.writes.append((req.method, path))
        if req.host == "uploads.github.com":
            self.assertEqual(req.method, "POST")
            self.assertTrue(path.startswith("releases/7/assets?name="))
            self.assertTrue(self.release["draft"])
            name = path.split("=")[1]
            self.assertEqual(req.data, (self.directory / name).read_bytes())
            digest = "wrong" if self.corrupt else hashlib.sha256(req.data).hexdigest()
            result = dict(name=name, state="uploaded", digest="sha256:" + digest)
            self.release["assets"].append(result)
            if self.edit_notes:
                self.release["body"] = "Edited during upload\n" + publish.MARKER
            if self.advance:
                self.head = "newer"
        else:
            self.assertEqual(req.host, "api.github.com")
            if path.startswith("releases?"):
                result = [self.release] if self.release else []
            elif path == "git/ref/heads/master":
                result = {"object": {"sha": self.head}}
            elif path == "git/matching-refs/tags/v1.2.3":
                result = self.refs
            elif (req.method, path) == ("POST", "releases"):
                self.assertIsNone(self.release)
                self.release = self.draft(**json.loads(req.data))
                self.assertTrue(self.release["draft"])
                result = self.release
            elif path == "releases/7":
                if req.method == "PATCH":
                    self.assertTrue(self.release["draft"])
                    self.release.update(json.loads(req.data))
                result = self.release
            elif (req.method, path) == ("DELETE", "releases/assets/8"):
                self.assertTrue(self.release["draft"])
                self.release["assets"] = [a for a in self.release["assets"] if a.get("id") != 8]
                result = None
            else:
                self.fail(f"Unexpected request {req.method} {path}")
        response = BytesIO(json.dumps(result).encode())
        response.status = 204 if result is None else 200
        return response

    def draft(self, **fields):
        return {
            "id": 7, "tag_name": "v1.2.3", "draft": True, "target_commitish": self.commit,
            "author": {"login": "github-actions[bot]"}, "body": publish.MARKER, "assets": [],
            "html_url": "https://github.com/pkg-tool/kbsw/releases/tag/v1.2.3", **fields,
        }

    def run_release(self):
        publish.publish(self.directory, "1.2.3", self.commit)

    def test_publishes_all_verified_assets_together(self):
        self.run_release()
        self.assertEqual(self.release["target_commitish"], self.commit)
        self.assertFalse(self.release["draft"])
        self.assertEqual({a["name"] for a in self.release["assets"]}, self.names | {"SHA256SUMS"})
        lines = (self.directory / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(lines, [f"{hashlib.sha256(n.encode()).hexdigest()}  {n}" for n in sorted(self.names)])

    def test_existing_public_release_is_untouched(self):
        self.release = self.draft(draft=False, target_commitish="older")
        self.run_release()
        self.assertEqual(self.writes, [])

    def test_publishes_only_the_matching_notes_and_all_download_links(self):
        highlights = "## Selected text\n\n`ghbdtn` → `привет`"
        (self.notes / "1.2.3.md").write_text(highlights + "\n", encoding="utf-8")
        (self.notes / "1.2.2.md").write_text("Earlier release", encoding="utf-8")
        self.run_release()
        body = self.release["body"]
        self.assertTrue(body.startswith(highlights + "\n\n## Downloads"))
        self.assertNotIn("Earlier release", body)
        self.assertIn("https://github.com/pkg-tool/kbsw/blob/v1.2.3/README.md", body)
        for name in self.names | {"SHA256SUMS"}:
            self.assertIn(f"](https://github.com/pkg-tool/kbsw/releases/download/v1.2.3/{name})", body)
        self.assertFalse(self.release["draft"])

    def test_missing_or_blank_notes_prevent_draft_creation_and_updates(self):
        (self.notes / "1.2.2.md").write_text("Earlier release", encoding="utf-8")
        path = self.notes / "1.2.3.md"
        path.unlink()
        for text in (None, "", " \n\t "):
            if text is not None:
                path.write_text(text, encoding="utf-8")
            for draft in (False, True):
                self.release = self.draft() if draft else None
                with self.subTest(text=text, draft=draft), self.assertRaisesRegex(
                    ValueError, r"Missing or empty release notes: .*1\.2\.3\.md"
                ):
                    self.run_release()
                self.assertEqual(self.writes, [])

    def test_changed_notes_prevent_publication(self):
        self.edit_notes = True
        with self.assertRaisesRegex(ValueError, "Release draft"):
            self.run_release()
        self.assertTrue(self.release["draft"])

    def test_resume_own_partial_draft(self):
        name = "kbd53-1.2.3-macos-arm64.dmg"
        digest = hashlib.sha256(name.encode()).hexdigest()
        self.release = self.draft(assets=[
            dict(id=8, name="SHA256SUMS", state="starter"),
            dict(id=9, name=name, digest="sha256:" + digest, state="uploaded"),
        ])
        self.run_release()
        self.assertIn(("DELETE", "releases/assets/8"), self.writes)
        self.assertNotIn(("POST", "releases/7/assets?name=" + name), self.writes)
        self.assertFalse(self.release["draft"])

    def test_wrong_digest_prevents_publication(self):
        self.corrupt = True
        with self.assertRaisesRegex(ValueError, "checksums"):
            self.run_release()
        self.assertTrue(self.release["draft"])

    def test_published_during_retry_does_not_replace_an_asset(self):
        draft = self.draft(assets=[dict(id=8, name="SHA256SUMS", state="starter")])
        self.release = dict(draft, draft=False)
        with self.assertRaisesRegex(ValueError, "published release"):
            publish.upload_assets(draft, self.directory, {"SHA256SUMS": "new"})
        self.assertEqual(self.writes, [])

    def test_newer_push_before_or_during_upload_prevents_publication(self):
        self.head = "newer"
        self.run_release()
        self.assertEqual(self.writes, [])
        self.head = self.commit
        self.advance = True
        self.run_release()
        self.assertTrue(self.release["draft"])

    def test_conflicting_tag_and_unrelated_draft_are_untouched(self):
        self.refs = [{"ref": "refs/tags/v1.2.3", "object": {"sha": "older"}}]
        with self.assertRaisesRegex(ValueError, "different commit"):
            self.run_release()
        self.release = self.draft(body="manual draft")
        with self.assertRaisesRegex(ValueError, "unrelated draft"):
            self.run_release()
        self.assertEqual(self.writes, [])

    def test_incomplete_or_unexpected_inputs_never_reach_a_draft(self):
        path = self.directory / "kbd53-1.2.3-macos-arm64.dmg"
        path.unlink()
        for kind in ("missing", "empty", "link", "extra"):
            if kind == "empty":
                path.touch()
            if kind == "link":
                path.unlink()
                path.symlink_to("kbd53-1.2.3-macos-arm64.zip")
            if kind == "extra":
                path.unlink()
                path.write_bytes(b"ok")
                (self.directory / ".env").write_bytes(b"unexpected")
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                self.run_release()
        self.assertEqual(self.writes, [])


if __name__ == "__main__":
    unittest.main()
