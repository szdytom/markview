"""Exercise release R8 output against the real JNI and manifest contract."""

from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

from build import build_dex
from config import load, sdk_directory

ROOT = Path(__file__).resolve().parent.parent
MARKVIEW = "Lio/github/szdytom/markview/MarkviewActivity;"
PANIC = "Lio/github/szdytom/markview/MarkviewActivity$NativePanic;"
ERROR_ACTIVITY = "Lio/github/szdytom/markview/ErrorActivity;"
READER_PROVIDER = "Lio/github/szdytom/markview/ReaderProvider;"
PROTECTED_CLASSES = {
    MARKVIEW,
    PANIC,
    ERROR_ACTIVITY,
    READER_PROVIDER,
}
ENTRY_METHODS = {
    ERROR_ACTIVITY: {"<init>", "onCreate", "onDestroy"},
    READER_PROVIDER: {"<init>", "onCreate", "getType", "openFile", "query"},
}
JNI_CALLED_METHODS = {
    "backgroundTask",
    "chooseOutput",
    "copyText",
    "inputFocus",
    "inputMenu",
    "openExternal",
    "pasteText",
    "phoneLayout",
    "pickDocument",
    "pickFolder",
    "publishExport",
    "showError",
    "smallestWidthDp",
    "systemBars",
}
NATIVE_METHODS = {
    "nativeBridgeReferencesReleased",
    "nativeDelete",
    "nativeResult",
    "nativeSharedUrl",
    "nativeSnapshot",
    "nativeTestFailure",
}


def class_section(dump, descriptor):
    marker = f"Class descriptor  : '{descriptor}'"
    start = dump.index(marker)
    end = re.search(r"^Class #", dump[start + 1:], re.M)
    return dump[start:start + 1 + end.start()] if end else dump[start:]


class ReleaseR8Test(unittest.TestCase):
    def test_release_r8_preserves_jni_and_manifest_entry_points(self):
        if not (shutil.which("javac") and shutil.which("java")):
            self.skipTest("requires a JDK")
        config = load(ROOT)
        sdk = sdk_directory()
        tools = sdk / "build-tools" / config["build-tools"]
        android = sdk / f"platforms/android-{config['target-sdk']}/android.jar"
        r8_jar = tools / "lib/d8.jar"
        dexdump = tools / "dexdump"
        missing = [str(path) for path in (android, r8_jar, dexdump) if not path.is_file()]
        if missing:
            self.skipTest("requires Android SDK files: " + ", ".join(missing))

        with tempfile.TemporaryDirectory() as directory:
            dex = build_dex(Path(directory), config, tools, android, release=True)
            dump = subprocess.run(
                [str(dexdump), str(dex)],
                check=True, capture_output=True, text=True,
            ).stdout

        descriptors = set(re.findall(r"^\s+Class descriptor\s+: '([^']+)'", dump, re.M))
        self.assertLessEqual(PROTECTED_CLASSES, descriptors)
        methods = set(re.findall(r"^\s+name\s+: '([^']+)'", class_section(dump, MARKVIEW), re.M))
        self.assertLessEqual(JNI_CALLED_METHODS | NATIVE_METHODS, methods)
        for descriptor, required in ENTRY_METHODS.items():
            with self.subTest(entry=descriptor):
                methods = set(re.findall(r"^\s+name\s+: '([^']+)'", class_section(dump, descriptor), re.M))
                self.assertLessEqual(required, methods)
        panic = class_section(dump, PANIC)
        self.assertRegex(panic, r"name\s+: '<init>'\s*\n\s+type\s+: '\(Ljava/lang/String;\)V'")


if __name__ == "__main__":
    unittest.main()
