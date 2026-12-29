"""Stage the explicit Android ACTION_SEND share intake plugin and manifest intent-filters."""
from pathlib import Path
import shutil
import xml.etree.ElementTree as ET

ANDROID_NS = "http://schemas.android.com/apk/res/android"
ACTION_SEND = "android.intent.action.SEND"
ACTION_SEND_MULTIPLE = "android.intent.action.SEND_MULTIPLE"
CATEGORY_DEFAULT = "android.intent.category.DEFAULT"
ACTION_MAIN = "android.intent.action.MAIN"

SHARE_INTENT_FILTERS = (
    (ACTION_SEND, ("text/plain", "image/*", "application/pdf", "application/*")),
    (ACTION_SEND_MULTIPLE, ("image/*", "application/pdf")),
)


def _find_main_activity(application: ET.Element) -> ET.Element:
    name_attr = f"{{{ANDROID_NS}}}name"
    activities = application.findall("activity")
    for activity in activities:
        for flt in activity.findall("intent-filter"):
            for act in flt.findall("action"):
                if act.get(name_attr) == ACTION_MAIN:
                    return activity
    for activity in activities:
        name = activity.get(name_attr) or ""
        if name == ".MainActivity" or name.endswith(".MainActivity"):
            return activity
    if len(activities) == 1:
        return activities[0]
    raise RuntimeError("Generated Android manifest has no MainActivity")


def _has_share_filter(activity: ET.Element, action_name: str, mime_types: tuple[str, ...]) -> bool:
    name_attr = f"{{{ANDROID_NS}}}name"
    mime_attr = f"{{{ANDROID_NS}}}mimeType"
    for flt in activity.findall("intent-filter"):
        actions = {a.get(name_attr) for a in flt.findall("action")}
        categories = {c.get(name_attr) for c in flt.findall("category")}
        mimes = {d.get(mime_attr) for d in flt.findall("data")}
        if action_name in actions and CATEGORY_DEFAULT in categories and set(mime_types).issubset(mimes):
            return True
    return False


def _ensure_share_intent_filters(manifest: Path) -> None:
    if not manifest.is_file():
        raise RuntimeError("Generated AndroidManifest.xml is missing")
    ET.register_namespace("android", ANDROID_NS)
    document = ET.fromstring(manifest.read_text(encoding="utf-8"))
    application = document.find("application")
    if application is None:
        raise RuntimeError("Generated Android manifest has no application")
    main_activity = _find_main_activity(application)
    name_attr = f"{{{ANDROID_NS}}}name"
    mime_attr = f"{{{ANDROID_NS}}}mimeType"
    exported_attr = f"{{{ANDROID_NS}}}exported"
    changed = False

    # Android 12+ (API 31+) requires explicit android:exported="true" on any Activity
    # declaring intent-filters so launcher and ACTION_SEND share targets install cleanly.
    exported = main_activity.get(exported_attr)
    if exported is None:
        main_activity.set(exported_attr, "true")
        changed = True
    elif exported.lower() != "true":
        raise RuntimeError("MainActivity must declare android:exported=\"true\" for Android 12+ share intake")

    for action_name, mime_types in SHARE_INTENT_FILTERS:
        if _has_share_filter(main_activity, action_name, mime_types):
            continue
        flt = ET.SubElement(main_activity, "intent-filter")
        ET.SubElement(flt, "action", {name_attr: action_name})
        ET.SubElement(flt, "category", {name_attr: CATEGORY_DEFAULT})
        for mime in mime_types:
            ET.SubElement(flt, "data", {mime_attr: mime})
        changed = True
    if changed:
        manifest.write_text(ET.tostring(document, encoding="unicode"), encoding="utf-8")


def stage(app_root: Path) -> Path:
    source = app_root / "src-tauri/android/ShareIntakePlugin.kt"
    generated = app_root / "src-tauri/gen/android/app/src/main"
    if not generated.is_dir():
        raise RuntimeError("Run Tauri Android init before staging share intake")
    destination = generated / "java/org/bobagent/share/ShareIntakePlugin.kt"
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    if source.read_bytes() != destination.read_bytes():
        raise RuntimeError("Android share intake source copy verification failed")
    _ensure_share_intent_filters(generated / "AndroidManifest.xml")
    return destination


if __name__ == "__main__":
    stage(Path(__file__).resolve().parents[1])
    print("Android share intake plugin and intent-filters staged and verified")
