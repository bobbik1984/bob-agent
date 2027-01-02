"""Source-staging checks only: these are not an Android build or camera test."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("scanner_stage", Path(__file__).with_name("stage-android-scanner.py"))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

VAULT_SPEC = importlib.util.spec_from_file_location("vault_stage", Path(__file__).with_name("stage-android-vault.py"))
VAULT_MODULE = importlib.util.module_from_spec(VAULT_SPEC)
VAULT_SPEC.loader.exec_module(VAULT_MODULE)

SHARE_SPEC = importlib.util.spec_from_file_location("share_stage", Path(__file__).with_name("stage-android-share-intake.py"))
SHARE_MODULE = importlib.util.module_from_spec(SHARE_SPEC)
SHARE_SPEC.loader.exec_module(SHARE_MODULE)


class ScannerStageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bob-scanner-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.generated = self.root / "src-tauri/gen/android/app/src/main"
        self.gradle = self.root / "src-tauri/gen/android/app/build.gradle.kts"
        self.generated.mkdir(parents=True)
        self.gradle.write_text("plugins {}\n", encoding="utf-8")
        (self.generated / "AndroidManifest.xml").write_text("<manifest><application /></manifest>", encoding="utf-8")
        source = self.root / "src-tauri/android/PairingScannerPlugin.kt"
        source.parent.mkdir(parents=True)
        source.write_bytes((Path(__file__).resolve().parents[1] / "src-tauri/android/PairingScannerPlugin.kt").read_bytes())

    def test_staging_is_exact_and_idempotent(self):
        MODULE.stage(self.root)
        before = self.gradle.read_bytes()
        manifest = (self.generated / "AndroidManifest.xml").read_bytes()
        MODULE.stage(self.root)
        self.assertEqual(before, self.gradle.read_bytes())
        self.assertEqual(manifest, (self.generated / "AndroidManifest.xml").read_bytes())
        self.assertEqual(self.gradle.read_text(encoding="utf-8").count(MODULE.DEPENDENCY), 1)
        self.assertTrue((self.generated / "java/org/bobagent/scanner/PairingScannerPlugin.kt").is_file())
        self.assertTrue((self.generated / "res/values/bob_pairing_scanner.xml").is_file())
        self.assertTrue((self.generated / "res/values-zh-rCN/bob_pairing_scanner.xml").is_file())

    def test_unmanaged_dependency_is_not_overwritten(self):
        text = "dependencies { " + MODULE.DEPENDENCY + " }"
        self.gradle.write_text(text, encoding="utf-8")
        with self.assertRaises(RuntimeError):
            MODULE.stage(self.root)
        self.assertEqual(self.gradle.read_text(encoding="utf-8"), text)

    def test_incomplete_generated_shell_is_rejected(self):
        self.gradle.unlink()
        with self.assertRaises(RuntimeError):
            MODULE.stage(self.root)

    def test_duplicate_managed_markers_are_rejected(self):
        self.gradle.write_text(MODULE.BEGIN + MODULE.BEGIN + MODULE.END, encoding="utf-8")
        with self.assertRaises(RuntimeError):
            MODULE.stage(self.root)


class VaultStageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bob-vault-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.generated = self.root / "src-tauri/gen/android/app/src/main"
        self.generated.mkdir(parents=True)
        (self.generated / "AndroidManifest.xml").write_text("<manifest><application /></manifest>", encoding="utf-8")
        source = self.root / "src-tauri/android/DeviceVaultPlugin.kt"
        source.parent.mkdir(parents=True)
        source.write_bytes((Path(__file__).resolve().parents[1] / "src-tauri/android/DeviceVaultPlugin.kt").read_bytes())

    def test_vault_staging_injects_biometric_permissions_idempotently(self):
        VAULT_MODULE.stage(self.root)
        manifest = (self.generated / "AndroidManifest.xml").read_text(encoding="utf-8")
        self.assertEqual(manifest.count("android.permission.USE_BIOMETRIC"), 1)
        self.assertEqual(manifest.count("android.permission.USE_FINGERPRINT"), 1)
        self.assertEqual(manifest.count("android.permission.CAMERA"), 1)
        self.assertEqual(manifest.count("org.bobagent.vault.BobCameraFileProvider"), 1)
        self.assertTrue((self.generated / "res/xml/bob_camera_paths.xml").is_file())
        VAULT_MODULE.stage(self.root)
        manifest_after = (self.generated / "AndroidManifest.xml").read_text(encoding="utf-8")
        self.assertEqual(manifest, manifest_after)
        self.assertTrue((self.generated / "java/org/bobagent/vault/DeviceVaultPlugin.kt").is_file())


class ShareIntakeStageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="bob-share-stage-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.generated = self.root / "src-tauri/gen/android/app/src/main"
        self.generated.mkdir(parents=True)
        (self.generated / "AndroidManifest.xml").write_text(
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android">'
            '<application>'
            '<activity android:name=".MainActivity">'
            '<intent-filter>'
            '<action android:name="android.intent.action.MAIN" />'
            '<category android:name="android.intent.category.LAUNCHER" />'
            '</intent-filter>'
            '</activity>'
            '</application>'
            '</manifest>',
            encoding="utf-8",
        )
        source = self.root / "src-tauri/android/ShareIntakePlugin.kt"
        source.parent.mkdir(parents=True)
        source.write_bytes((Path(__file__).resolve().parents[1] / "src-tauri/android/ShareIntakePlugin.kt").read_bytes())

    def test_share_intake_staging_copies_plugin_and_injects_intent_filters_idempotently(self):
        SHARE_MODULE.stage(self.root)
        manifest = (self.generated / "AndroidManifest.xml").read_text(encoding="utf-8")
        self.assertEqual(manifest.count("android.intent.action.SEND\""), 1)
        self.assertEqual(manifest.count("android.intent.action.SEND_MULTIPLE\""), 1)
        self.assertIn('android:exported="true"', manifest)
        self.assertIn("text/plain", manifest)
        self.assertIn("image/*", manifest)
        self.assertIn("application/pdf", manifest)
        self.assertIn("application/*", manifest)
        self.assertTrue((self.generated / "java/org/bobagent/share/ShareIntakePlugin.kt").is_file())
        SHARE_MODULE.stage(self.root)
        manifest_after = (self.generated / "AndroidManifest.xml").read_text(encoding="utf-8")
        self.assertEqual(manifest, manifest_after)

    def test_share_intake_staging_rejects_non_exported_main_activity(self):
        (self.generated / "AndroidManifest.xml").write_text(
            '<manifest xmlns:android="http://schemas.android.com/apk/res/android">'
            '<application>'
            '<activity android:name=".MainActivity" android:exported="false">'
            '<intent-filter>'
            '<action android:name="android.intent.action.MAIN" />'
            '<category android:name="android.intent.category.LAUNCHER" />'
            '</intent-filter>'
            '</activity>'
            '</application>'
            '</manifest>',
            encoding="utf-8",
        )
        with self.assertRaises(RuntimeError):
            SHARE_MODULE.stage(self.root)


if __name__ == "__main__":
    unittest.main()
