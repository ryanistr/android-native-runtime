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

    @staticmethod
    def contract_tree(temp):
        root = Path(temp)
        for rel in (
            "system/system/bin/init",
            "system/system/bin/app_process64",
            "system/system/bin/app_process32",
            "system/system/lib64/libandroid_runtime.so",
            "system/system/etc/ueventd.rc",
            "vendor/odm/etc/build.prop",
            "vendor/waydroid.prop",
        ):
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("")
        (root / "system/system/etc/ueventd.rc").write_text(
            "subsystem cpu\nuevent_socket_rcvbuf_size 16M\n")
        (root / "system/system/build.prop").write_text("\n".join((
            "ro.build.version.release=13",
            "ro.build.version.sdk=33",
            "ro.build.id=TQ3A.230901.001",
            "ro.product.system.brand=waydroid",
            "ro.product.system.device=waydroid_x86_64",
            "ro.lineage.version=20.0-20260927-VANILLA-waydroid_x86_64",
            "ro.system.build.fingerprint=waydroid/lineage_waydroid_x86_64/waydroid_x86_64:13/TQ3A.230901.001/eng:userdebug/test-keys",
        )) + "\n")
        (root / "vendor/odm/etc/build.prop").write_text("\n".join((
            "ro.product.odm.brand=waydroid",
            "ro.product.odm.device=waydroid_x86_64",
            "ro.odm.build.fingerprint=waydroid/lineage_waydroid_x86_64/waydroid_x86_64:13/TQ3A.230901.001/eng:userdebug/test-keys",
            "ro.odm.product.cpu.abilist=x86_64,x86",
            "ro.odm.product.cpu.abilist32=x86",
            "ro.odm.product.cpu.abilist64=x86_64",
        )) + "\n")
        import zipfile
        for rel in (
            "system/system/framework/framework.jar",
            "system/system/framework/services.jar",
        ):
            path = root / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("classes.dex", b"dex")
        return root

    def test_contract_passes_and_blocks_version_or_anchor_drift(self):
        contract = stage.load_image_contract(stage.DEFAULT_IMAGE_CONTRACT)
        with tempfile.TemporaryDirectory() as temp:
            root = self.contract_tree(temp)
            stage.validate_image_contract(root, contract)
            build_prop = root / "system/system/build.prop"
            original = build_prop.read_text()
            build_prop.write_text(original.replace(
                "ro.build.version.release=13", "ro.build.version.release=14"))
            with self.assertRaises(SystemExit) as raised:
                stage.validate_image_contract(root, contract)
            self.assertIn("Android version/config changed", str(raised.exception))
            build_prop.write_text(original)
            ueventd = root / "system/system/etc/ueventd.rc"
            ueventd.write_text("subsystem cpu\n")
            with self.assertRaises(SystemExit) as raised:
                stage.validate_image_contract(root, contract)
            self.assertIn("ueventd anchor missing", str(raised.exception))
            ueventd.write_text("subsystem cpu\nuevent_socket_rcvbuf_size 16M\n")
            import zipfile
            with zipfile.ZipFile(
                    root / "system/system/framework/services.jar", "w") as archive:
                archive.writestr("classes2.dex", b"dex")
            with self.assertRaises(SystemExit) as raised:
                stage.validate_image_contract(root, contract)
            self.assertIn("anchor entry missing", str(raised.exception))


if __name__ == "__main__":
    unittest.main(verbosity=2)
