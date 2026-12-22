use std::ffi::{c_char, c_void};
use std::process::ExitCode;
use std::ptr;

type Object = *mut c_void;
type Input = *const c_void;
const DESCRIPTOR: &std::ffi::CStr = c"android.hardware.graphics.allocator.IAllocator";
const INSTANCE: &std::ffi::CStr = c"android.hardware.graphics.allocator.IAllocator/default";
const HASH: &[u8] = b"0dab5f7fc46756d126ac127cd6033fc242eff0aa";

extern "C" {
    fn AIBinder_Class_define(
        name: *const c_char,
        create: extern "C" fn(Object) -> Object,
        destroy: extern "C" fn(Object),
        transact: extern "C" fn(Object, u32, Input, Object) -> i32,
    ) -> Object;
    fn AIBinder_new(class: Input, args: Object) -> Object;
    fn AIBinder_markVintfStability(binder: Object);
    fn AServiceManager_addService(binder: Object, name: *const c_char) -> i32;
    fn ABinderProcess_startThreadPool();
    fn ABinderProcess_joinThreadPool();
    fn AParcel_readByteArray(
        input: Input,
        ctx: Object,
        alloc: extern "C" fn(Object, i32, *mut *mut i8) -> bool,
    ) -> i32;
    fn AParcel_readInt32(input: Input, value: *mut i32) -> i32;
    fn AParcel_writeInt32(output: Object, value: i32) -> i32;
    fn AParcel_writeString(output: Object, value: *const c_char, len: i32) -> i32;
    fn AStatus_fromServiceSpecificError(code: i32) -> Object;
    fn AParcel_writeStatusHeader(output: Object, status: Input) -> i32;
    fn AStatus_delete(status: Object);
    fn allocate_hidl(data: *const u8, len: usize, count: u32, reply: Object) -> i32;
}

extern "C" fn create(arg: Object) -> Object {
    arg
}
extern "C" fn destroy(_: Object) {}

extern "C" fn reserve(ctx: Object, len: i32, out: *mut *mut i8) -> bool {
    if !crate::request::valid(len, 1) {
        return false;
    }
    // SAFETY: readByteArray calls synchronously with our exclusive Vec and a writable slot.
    unsafe {
        let data = &mut *ctx.cast::<Vec<u8>>();
        data.resize(len as usize, 0);
        *out = data.as_mut_ptr().cast();
    }
    true
}

fn failure(reply: Object, code: i32) -> i32 {
    // SAFETY: reply lives through dispatch; writeStatusHeader borrows the status.
    unsafe {
        let status = AStatus_fromServiceSpecificError(code);
        let rc = AParcel_writeStatusHeader(reply, status);
        AStatus_delete(status);
        rc
    }
}

extern "C" fn transact(_: Object, code: u32, input: Input, reply: Object) -> i32 {
    // SAFETY: Binder lends both parcels for this callback; no pointers escape.
    unsafe {
        match code {
            1 => {
                let mut data = Vec::<u8>::new();
                let mut count = 0;
                if AParcel_readByteArray(input, ptr::from_mut(&mut data).cast(), reserve) != 0
                    || AParcel_readInt32(input, &mut count) != 0
                    || !crate::request::valid(data.len() as i32, count)
                {
                    return failure(reply, 0);
                }
                match allocate_hidl(data.as_ptr(), data.len(), count as u32, reply) {
                    err @ 1..=3 => failure(reply, err - 1),
                    rc => rc,
                }
            }
            0xffffff | 0xfffffe => {
                let rc = AParcel_writeInt32(reply, 0);
                if rc != 0 {
                    return rc;
                }
                if code == 0xffffff {
                    AParcel_writeInt32(reply, 1)
                } else {
                    AParcel_writeString(reply, HASH.as_ptr().cast(), HASH.len() as i32)
                }
            }
            _ => -74,
        }
    }
}

pub fn serve() -> ExitCode {
    // SAFETY: names and callbacks are static; the service owns the binder until process exit.
    unsafe {
        let class = AIBinder_Class_define(DESCRIPTOR.as_ptr(), create, destroy, transact);
        if class.is_null() {
            return ExitCode::FAILURE;
        }
        let binder = AIBinder_new(class, ptr::null_mut());
        if binder.is_null() {
            return ExitCode::FAILURE;
        }
        AIBinder_markVintfStability(binder);
        ABinderProcess_startThreadPool();
        if AServiceManager_addService(binder, INSTANCE.as_ptr()) != 0 {
            return ExitCode::FAILURE;
        }
        ABinderProcess_joinThreadPool();
    }
    ExitCode::FAILURE
}
