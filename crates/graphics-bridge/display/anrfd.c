// JNI bridge that exports an Android HardwareBuffer's native handle
// (dmabuf fds + int payload) over the display fd channel.
#include <jni.h>

#include <android/hardware_buffer_jni.h>

// Called from org.anr.DisplayHost as
//   static native boolean sendHardwareBuffer(HardwareBuffer buffer, int socketFd);
JNIEXPORT jboolean JNICALL
Java_org_anr_DisplayHost_sendHardwareBuffer(JNIEnv *env, jclass clazz,
                                            jobject buffer, jint socket_fd) {
    AHardwareBuffer *hardware_buffer = AHardwareBuffer_fromHardwareBuffer(env, buffer);
    if (hardware_buffer == NULL) {
        return JNI_FALSE;
    }
    return AHardwareBuffer_sendHandleToUnixSocket(hardware_buffer, socket_fd) == 0
               ? JNI_TRUE
               : JNI_FALSE;
}
