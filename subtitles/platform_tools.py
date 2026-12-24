"""What differs between Linux and Windows for the subtitle scripts."""
import ctypes
import os
import subprocess
import time


def free_memory():
    """Memory that can still be used, in bytes; 0 when it is not known."""
    try:
        if os.name == 'nt':
            class Status(ctypes.Structure):
                _fields_ = [('size', ctypes.c_ulong), ('load', ctypes.c_ulong)] + [
                    (name, ctypes.c_ulonglong) for name in ('total', 'free', 'a', 'b', 'c', 'd', 'e')]
            status = Status(size=ctypes.sizeof(Status))
            ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status))
            return status.free
        with open('/proc/meminfo') as f:
            return next(int(line.split()[1]) * 1024 for line in f if line.startswith('MemAvailable:'))
    except Exception:  # noqa: BLE001
        return 0


def lock(file):
    """Holds the file for this process until it is closed; waits for whoever has it."""
    if os.name != 'nt':
        import fcntl
        fcntl.flock(file, fcntl.LOCK_EX)
        return
    import msvcrt
    while True:
        try:
            file.seek(0)
            msvcrt.locking(file.fileno(), msvcrt.LK_NBLCK, 1)
            return
        except OSError:
            time.sleep(0.2)


_jobs = []  # a Windows job ends its processes when its last handle closes: kept until this process ends


def start_bound(cmd):
    """Starts a program that ends with this process, also when this one is killed."""
    quiet = {'stdout': subprocess.DEVNULL, 'stderr': subprocess.DEVNULL}
    if os.name != 'nt':
        import signal
        # PR_SET_PDEATHSIG with SIGKILL: with SIGTERM whisper-server can hang while it loads.
        return subprocess.Popen(cmd, preexec_fn=lambda: ctypes.CDLL(None).prctl(1, signal.SIGKILL), **quiet)
    proc = subprocess.Popen(cmd, creationflags=subprocess.CREATE_NO_WINDOW, **quiet)
    from ctypes import wintypes
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    kernel.CreateJobObjectW.restype = wintypes.HANDLE
    kernel.CreateJobObjectW.argtypes = [ctypes.c_void_p, wintypes.LPCWSTR]
    kernel.SetInformationJobObject.argtypes = [wintypes.HANDLE, ctypes.c_int, ctypes.c_void_p, wintypes.DWORD]
    kernel.AssignProcessToJobObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
    job = kernel.CreateJobObjectW(None, None)
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION, with LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
    info = (ctypes.c_byte * (144 if ctypes.sizeof(ctypes.c_void_p) == 8 else 112))()
    ctypes.cast(ctypes.byref(info, 16), ctypes.POINTER(wintypes.DWORD))[0] = 0x2000
    kernel.SetInformationJobObject(job, 9, info, len(info))
    kernel.AssignProcessToJobObject(job, int(proc._handle))
    _jobs.append(job)
    return proc
