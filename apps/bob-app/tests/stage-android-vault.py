"""Copy reviewed native source into the generated Tauri shell; no SDK operations."""
from pathlib import Path
import shutil
import xml.etree.ElementTree as ET

REQUIRED_PERMISSIONS = (
    "android.permission.USE_BIOMETRIC",
    "android.permission.USE_FINGERPRINT",
    "android.permission.CAMERA",
)

CAMERA_PROVIDER_NAME = "org.bobagent.vault.BobCameraFileProvider"
CAMERA_PROVIDER_AUTH = "${applicationId}.bobcamera.fileprovider"
CAMERA_PATHS_XML = '<?xml version="1.0" encoding="utf-8"?>\n<paths>\n    <cache-path name="bob_camera" path="bob_camera_tmp/" />\n</paths>\n'


def _ensure_manifest_permissions_and_camera_provider(manifest: Path, generated_main: Path) -> None:
    if not manifest.is_file():
        return
    android_ns = "http://schemas.android.com/apk/res/android"
    ET.register_namespace("android", android_ns)
    document = ET.fromstring(manifest.read_text(encoding="utf-8"))
    existing = {
        el.get(f"{{{android_ns}}}name")
        for el in document.findall("uses-permission")
    }
    changed = False
    for perm in REQUIRED_PERMISSIONS:
        if perm not in existing:
            el = ET.SubElement(document, "uses-permission")
            el.set(f"{{{android_ns}}}name", perm)
            existing.add(perm)
            changed = True

    application = document.find("application")
    if application is not None:
        providers = [
            p for p in application.findall("provider")
            if p.get(f"{{{android_ns}}}name") == CAMERA_PROVIDER_NAME
        ]
        if not providers:
            prov = ET.SubElement(application, "provider")
            prov.set(f"{{{android_ns}}}name", CAMERA_PROVIDER_NAME)
            prov.set(f"{{{android_ns}}}authorities", CAMERA_PROVIDER_AUTH)
            prov.set(f"{{{android_ns}}}exported", "false")
            prov.set(f"{{{android_ns}}}grantUriPermissions", "true")
            meta = ET.SubElement(prov, "meta-data")
            meta.set(f"{{{android_ns}}}name", "android.support.FILE_PROVIDER_PATHS")
            meta.set(f"{{{android_ns}}}resource", "@xml/bob_camera_paths")
            changed = True

    if changed:
        manifest.write_text(ET.tostring(document, encoding="unicode"), encoding="utf-8")

    xml_path = generated_main / "res/xml/bob_camera_paths.xml"
    xml_path.parent.mkdir(parents=True, exist_ok=True)
    if not xml_path.is_file() or xml_path.read_text(encoding="utf-8") != CAMERA_PATHS_XML:
        xml_path.write_text(CAMERA_PATHS_XML, encoding="utf-8")


def stage(app_root: Path) -> Path:
    source = app_root / "src-tauri/android/DeviceVaultPlugin.kt"
    generated = app_root / "src-tauri/gen/android/app/src/main"
    if not generated.is_dir():
        raise RuntimeError("Run Tauri Android init before staging the native vault")
    destination = generated / "java/org/bobagent/vault/DeviceVaultPlugin.kt"
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    if source.read_bytes() != destination.read_bytes():
        raise RuntimeError("Android vault source copy verification failed")
    _ensure_manifest_permissions_and_camera_provider(generated / "AndroidManifest.xml", generated)
    return destination


if __name__ == "__main__":
    stage(Path(__file__).resolve().parents[1])
    print("Android native vault source staged and verified")
