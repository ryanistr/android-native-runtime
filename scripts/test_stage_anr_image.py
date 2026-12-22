import tempfile
import unittest
from pathlib import Path

import stage_anr_image as stage


class StagingTransforms(unittest.TestCase):
    def test_ueventd_rcvbuf(self):
        text = "subsystem cpu\nuevent_socket_rcvbuf_size 16M\n"
        self.assertEqual(
            stage.patch_ueventd(text),
            "subsystem cpu\nuevent_socket_rcvbuf_size 1M\n")
        with self.assertRaises(SystemExit):
            stage.patch_ueventd("subsystem cpu\n")

    def test_system_build_prop_targets_and_idempotence(self):
        base = "\n".join((
            "ro.build.version.release=13",
            "ro.dalvik.vm.native.bridge=0",
            "ro.system.product.cpu.abilist=x86_64,x86",
            "ro.com.google.clientidbase=android-google",
            "# end of file",
        )) + "\n"
        patched = stage.patch_system_build_prop(base)
        lines = patched.splitlines()
        self.assertIn("ro.build.version.release=13", lines)
        self.assertIn("ro.com.google.clientidbase=android-google", lines)
        self.assertNotIn("ro.dalvik.vm.native.bridge=0", lines)
        for prop in (
            "ro.dalvik.vm.native.bridge=libndk_translation.so",
            "ro.enable.native.bridge.exec=1",
            "ro.dalvik.vm.isa.arm64=x86_64",
            "ro.system.product.cpu.abilist=x86_64,arm64-v8a,x86",
            "ro.anr.headless=1",
        ):
            self.assertIn(prop, lines)
        self.assertEqual(stage.patch_system_build_prop(patched), patched)

    def test_odm_build_prop_abi_lists(self):
        base = "\n".join((
            "ro.odm.product.cpu.abilist=x86_64,x86",
            "ro.odm.product.cpu.abilist32=x86",
            "ro.odm.product.cpu.abilist64=x86_64",
            "persist.example=1",
        )) + "\n"
        patched = stage.patch_odm_build_prop(base)
        self.assertIn("ro.odm.product.cpu.abilist=x86_64,arm64-v8a,x86",
                      patched.splitlines())
        self.assertIn("ro.odm.product.cpu.abilist64=x86_64,arm64-v8a",
                      patched.splitlines())
        self.assertIn("persist.example=1", patched.splitlines())
        with self.assertRaises(SystemExit):
            stage.patch_odm_build_prop("ro.other=1\n")

    def test_trim_profile_removes_stock_and_keeps_required(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for rel in stage.TRIM_COMPONENTS:
                (root / rel).mkdir(parents=True)
            (root / "product/media").mkdir(parents=True)
            (root / "product/media/bootanimation.zip").write_bytes(b"zip")
            (root / "product/media/bootanimation-dark.zip").symlink_to(
                "bootanimation.zip")
            for keep in (
                "product/app/webview",
                "system_ext/priv-app/Settings",
                "system_ext/priv-app/SystemUI",
                "system_ext/priv-app/StorageManager",
                "priv-app/PackageInstaller",
                "priv-app/DocumentsUI",
                "priv-app/NetworkStack",
                "app/KeyChain",
                "app/CertInstaller",
                "priv-app/SettingsProvider",
            ):
                (root / keep).mkdir(parents=True)
            removed = stage.apply_trim(root)
            self.assertEqual(removed, sorted(
                list(stage.TRIM_COMPONENTS) +
                list(stage.TRIM_BOOT_ANIMATION)))
            for rel in stage.TRIM_COMPONENTS:
                self.assertFalse((root / rel).exists())
            self.assertFalse((root / "product/media/bootanimation.zip").exists())
            self.assertFalse(
                (root / "product/media/bootanimation-dark.zip").is_symlink())
            for keep in (
                "product/app/webview",
                "system_ext/priv-app/Settings",
                "system_ext/priv-app/SystemUI",
                "system_ext/priv-app/StorageManager",
                "priv-app/PackageInstaller",
                "priv-app/DocumentsUI",
                "priv-app/NetworkStack",
                "app/KeyChain",
                "app/CertInstaller",
                "priv-app/SettingsProvider",
            ):
                self.assertTrue((root / keep).is_dir())
            with self.assertRaises(SystemExit):
                stage.apply_trim(root)

    def test_proprietary_component_detection(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "product/priv-app/Phonesky").mkdir(parents=True)
            (root / "app/Etar").mkdir(parents=True)
            self.assertEqual(stage.proprietary_components(root),
                             ["product/priv-app/Phonesky"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
