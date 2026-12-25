set -eu
mount --make-rprivate /
mount -t tmpfs -o mode=0700,nosuid,nodev tmpfs "$stage"
cd "$stage"
mkdir root upper work vupper vwork
root=$stage/root
system_lower=$system
if [ -n "${module_system_lowers:-}" ]; then system_lower="$module_system_lowers:$system"; fi
vendor_lower=$vendor
if [ -n "${module_vendor_lowers:-}" ]; then vendor_lower="$module_vendor_lowers:$vendor"; fi
mount -t overlay overlay -o "lowerdir=$system_lower,upperdir=$stage/upper,workdir=$stage/work" "$root"
mount -t overlay overlay -o "lowerdir=$vendor_lower,upperdir=$stage/vupper,workdir=$stage/vwork" "$root/vendor"
if [ -n "${module_system_lowers:-}" ]; then
    mkdir "$stage/supper" "$stage/swork"
    mount -t overlay overlay -o "lowerdir=$module_system_lowers:$root/system,upperdir=$stage/supper,workdir=$stage/swork" "$root/system"
fi
if [ -n "${module_vendor_lowers:-}" ]; then
    mkdir "$stage/vupper2" "$stage/vwork2"
    mount -t overlay overlay -o "lowerdir=$module_vendor_lowers:$root/vendor,upperdir=$stage/vupper2,workdir=$stage/vwork2" "$root/vendor"
fi
test -f "$root/system/lib64/libndk_translation.so"
test -x "$root/system/bin/init"
test -d "$root/vendor/odm/etc"
while [ "$#" -gt 0 ]; do
    src=$1
    dst=$root$2
    shift 2
    test "$(realpath -e "$src")" = "$src"
    test -f "$src"
    test "$(realpath -e "$dst")" = "$dst"
    test -f "$dst"
    mount --bind "$src" "$dst"
    mount -o remount,bind,ro,nosuid,nodev,noexec "$dst"
done
mkdir -p "$root/sbin"
for name in magisk magisk64 magisk32; do
    ln -sf /system/bin/anr-modules "$root/sbin/$name"
done
if [ ! -e "$root/system/bin/su" ]; then
    ln -s anr-su "$root/system/bin/su"
fi
sed -i 's/priority -20/priority 0/' "$root/system/etc/init/hw/init.zygote64_32.rc"
sed -i '/^[[:space:]]*rlimit memlock 1073741824 1073741824$/d' "$root/system/etc/init/bpfloader.rc"
sed -i 's/^ro.odm.product.cpu.abilist=.*/ro.odm.product.cpu.abilist=x86_64,arm64-v8a,x86/
s/^ro.odm.product.cpu.abilist64=.*/ro.odm.product.cpu.abilist64=x86_64,arm64-v8a/' "$root/vendor/odm/etc/build.prop"
sed -i '/^ro.dalvik.vm.native.bridge=/d
/^ro.enable.native.bridge.exec=/d
/^ro.dalvik.vm.isa.arm64=/d
s/^ro.system.product.cpu.abilist=.*/ro.system.product.cpu.abilist=x86_64,arm64-v8a,x86/
s/^ro.system.product.cpu.abilist64=.*/ro.system.product.cpu.abilist64=x86_64,arm64-v8a/' "$root/system/build.prop"
cat >> "$root/system/build.prop" <<'PROPS'

ro.dalvik.vm.native.bridge=libndk_translation.so
ro.enable.native.bridge.exec=1
ro.dalvik.vm.isa.arm64=x86_64
PROPS
printf '%s\n' "$props" >> "$root/system/build.prop"
if [ -n "${module_dirs:-}" ]; then
    old_ifs=$IFS
    IFS=:
    for module_dir in $module_dirs; do
        if [ -f "$module_dir/system.prop" ]; then
            cat "$module_dir/system.prop" >> "$root/system/build.prop"
        fi
    done
    IFS=$old_ifs
fi
for dir in dev mnt linkerconfig tmp; do
    mkdir -p "$root/$dir"
    mount -t tmpfs -o mode=0755,nosuid tmpfs "$root/$dir"
done
chmod 1777 "$root/tmp"
test -f "$display_jar"
cp "$display_jar" "$root/dev/anr-display.jar"
chmod 0444 "$root/dev/anr-display.jar"
chown 0:0 "$root/dev/anr-display.jar"
mount --bind "$data" "$root/data"
mount -o remount,bind,nosuid,nodev "$root/data"
mkdir -p "$root/mnt/old_root" "$root/dev/pts" "$root/dev/dri" "$root/dev/socket" \
    "$root/dev/binderfs" "$root/dev/input" "$root/run/user/1000"
chown 1000:1000 "$root/dev/input"
mount -t binder binder "$root/dev/binderfs"
bind_file() {
    : > "$root/$2"
    mount --bind "$1" "$root/$2"
}
for n in binder hwbinder vndbinder; do
    chmod 0666 "$root/dev/binderfs/$n"
    bind_file "$root/dev/binderfs/$n" "dev/$n"
done
for n in null zero random urandom; do bind_file "/dev/$n" "dev/$n"; done
bind_file /dev/fuse dev/fuse
bind_file /dev/null dev/kmsg
bind_file /dev/null dev/console
bind_file /dev/dri/renderD128 dev/dri/renderD128
bind_file "$display" run/user/1000/wayland-0
if [ -n "${rootsvc_socket:-}" ] && [ -S "$rootsvc_socket" ]; then
    mkdir -p "$root/dev/anr"
    bind_file "$rootsvc_socket" dev/anr/rootsvc-host.sock
fi
if [ -n "${storage_mounts:-}" ]; then
    printf '%s\n' "$storage_mounts" | while IFS='	' read -r type pkg src; do
        [ -n "$pkg" ] && [ -n "$src" ] || continue
        if [ "$type" = internal ]; then
            target="$root/data/.anr-game-storage/$pkg"
            mkdir -p "$target"
            mount --bind "$src" "$target"
            continue
        fi
        for kind in data obb; do
            target="$root/data/media/0/Android/$kind/$pkg"
            mkdir -p "$target"
            mount --bind "$src" "$target"
        done
    done
fi
mount -t devpts devpts -o newinstance,ptmxmode=0666,mode=0620,gid=5 "$root/dev/pts"
mount -t proc proc -o nosuid,nodev,noexec "$root/proc"
mount -t sysfs sysfs -o ro,nosuid,noexec,nodev "$root/sys"
cg_rel=$(sed -n 's/^0:://p' /proc/self/cgroup)
mount --bind "/sys/fs/cgroup$cg_rel" "$root/sys/fs/cgroup"
cd "$root"
exec "$bootstrap"
