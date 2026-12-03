use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use auler_store::ReviewAccess;
use serde::{Serialize, de::DeserializeOwned};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_READ_DATA,
    FILE_WRITE_DATA, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SYNCHRONIZE, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_REJECT_REMOTE_CLIENTS, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject,
};

use crate::activity::Activity;
use crate::broker::{Broker, CLIENT_READY};
use crate::stdio::MAX_MESSAGE;
use crate::{ActivitySnapshot, ClientRequest, Permissions, ToolError, ToolResult};

const TRANSACTION_TIME: Duration = Duration::from_secs(5);
const PIPE_BUFFER: u32 = 64 * 1024;
const READY: u8 = 1;

/// A local endpoint issued for one activated scope. A new scope receives a new ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint(String);

impl Endpoint {
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 32
            && value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| Self(value.to_owned()))
    }

    pub fn id(&self) -> &str {
        &self.0
    }

    fn create() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        Ok(Self(format!("{:032x}", u128::from_le_bytes(random))))
    }

    fn pipe_name(&self) -> Vec<u16> {
        wide(&format!(r"\\.\pipe\Auler-MCP-{}", self.0))
    }
}

pub struct Host {
    endpoint: Endpoint,
    access: ReviewAccess,
    stop: Arc<OwnedHandle>,
    worker: JoinHandle<()>,
    activity: Arc<Mutex<Activity>>,
}

impl Host {
    pub fn start(access: ReviewAccess, permissions: Permissions) -> io::Result<Self> {
        if !access.is_active() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let endpoint = Endpoint::create()?;
        let pipe = Pipe::listen(&endpoint)?;
        let stop = Arc::new(event()?);
        let worker_stop = Arc::clone(&stop);
        let broker = Broker::new(access.clone(), permissions);
        let activity = Arc::new(Mutex::new(Activity::default()));
        let worker_activity = Arc::clone(&activity);
        let worker = std::thread::Builder::new()
            .name("auler-mcp-host".into())
            .spawn(move || run_host(&pipe, &worker_stop, &broker, &worker_activity))?;
        Ok(Self {
            endpoint,
            access,
            stop,
            worker,
            activity,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn activity(&self) -> ActivitySnapshot {
        self.activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot(!self.worker.is_finished() && self.access.is_active())
    }

    pub fn stop(&self) {
        self.access.revoke();
        // Wakes any pending overlapped connection or transfer.
        unsafe {
            SetEvent(self.stop.as_raw_handle());
        }
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn call(endpoint: &Endpoint, request: ClientRequest) -> ToolResult {
    let transact = || -> io::Result<ToolResult> {
        let pipe = Pipe::dial(endpoint)?;
        let deadline = Instant::now() + TRANSACTION_TIME;
        pipe.write_value(&request, None, deadline)?;
        let response = pipe.read_value(None, deadline)?;
        let _ = pipe.write_bytes(&[READY], None, deadline);
        Ok(response)
    };
    transact().unwrap_or_else(|_| Err(ToolError::unavailable()))
}

fn run_host(pipe: &Pipe, stop: &OwnedHandle, broker: &Broker, activity: &Mutex<Activity>) {
    while !signaled(stop) {
        if let Err(error) = pipe.connect(stop) {
            match error.raw_os_error().map(|value| value as u32) {
                Some(ERROR_NO_DATA | ERROR_BROKEN_PIPE) => {
                    pipe.disconnect();
                    continue;
                }
                _ => break,
            }
        }
        let deadline = Instant::now() + TRANSACTION_TIME;
        if let Ok(request) = pipe.read_value::<ClientRequest>(Some(stop), deadline) {
            let audit = activity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .accept(pipe.client_pid(), &request);
            let reply = if request.name == CLIENT_READY {
                Ok(serde_json::json!({}))
            } else {
                broker.dispatch(request)
            };
            activity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finish(audit, &reply);
            if signaled(stop) {
                break;
            }
            let deadline = Instant::now() + TRANSACTION_TIME;
            let mut written = pipe.write_value(&reply, Some(stop), deadline);
            if written
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
            {
                let limited: ToolResult = Err(ToolError::new(
                    "result_too_large",
                    "The result exceeds 2 MiB. Request fewer data types or split the input into smaller batches.",
                ));
                written = pipe.write_value(&limited, Some(stop), deadline);
            }
            if written.is_ok() {
                // The client acknowledges consumption before the server discards pipe buffers.
                let _ = pipe.read_bytes(&mut [0u8; 1], Some(stop), deadline);
            }
        }
        // Every accepted client is disconnected before reusing the listener instance.
        pipe.disconnect();
    }
}

struct Pipe(OwnedHandle);

impl Pipe {
    fn client_pid(&self) -> Option<u32> {
        let mut pid = 0;
        (unsafe { GetNamedPipeClientProcessId(self.0.as_raw_handle(), &mut pid) } != 0)
            .then_some(pid)
    }
    fn disconnect(&self) {
        unsafe {
            DisconnectNamedPipe(self.0.as_raw_handle());
        }
    }

    fn listen(endpoint: &Endpoint) -> io::Result<Self> {
        let descriptor = user_descriptor()?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let name = endpoint.pipe_name();
        // The descriptor grants this user access; remote clients and extra instances are refused.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER,
                PIPE_BUFFER,
                1_500,
                &attributes,
            )
        };
        owned(handle).map(Self)
    }

    fn dial(endpoint: &Endpoint) -> io::Result<Self> {
        let name = endpoint.pipe_name();
        let open = || {
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            owned(handle).map(Self)
        };
        match open() {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                if unsafe { WaitNamedPipeW(name.as_ptr(), 1_500) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                open()
            }
            outcome => outcome,
        }
    }

    fn connect(&self, stop: &OwnedHandle) -> io::Result<()> {
        match self.overlapped(Some(stop), INFINITE, |operation| unsafe {
            ConnectNamedPipe(self.0.as_raw_handle(), operation)
        }) {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => Ok(()),
            outcome => outcome.map(|_| ()),
        }
    }

    fn read_value<T: DeserializeOwned>(
        &self,
        stop: Option<&OwnedHandle>,
        deadline: Instant,
    ) -> io::Result<T> {
        let mut size = [0u8; 4];
        self.read_bytes(&mut size, stop, deadline)?;
        let size = u32::from_le_bytes(size) as usize;
        if size > MAX_MESSAGE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; size];
        self.read_bytes(&mut body, stop, deadline)?;
        serde_json::from_slice(&body).map_err(io::Error::from)
    }

    fn write_value(
        &self,
        value: &impl Serialize,
        stop: Option<&OwnedHandle>,
        deadline: Instant,
    ) -> io::Result<()> {
        let body = serde_json::to_vec(value)?;
        if body.len() > MAX_MESSAGE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.write_bytes(&(body.len() as u32).to_le_bytes(), stop, deadline)?;
        self.write_bytes(&body, stop, deadline)
    }

    fn read_bytes(
        &self,
        mut out: &mut [u8],
        stop: Option<&OwnedHandle>,
        deadline: Instant,
    ) -> io::Result<()> {
        while !out.is_empty() {
            let size = self.overlapped(stop, remaining(deadline)?, |operation| unsafe {
                ReadFile(
                    self.0.as_raw_handle(),
                    out.as_mut_ptr(),
                    out.len() as u32,
                    null_mut(),
                    operation,
                )
            })? as usize;
            if size == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            out = &mut out[size..];
        }
        Ok(())
    }

    fn write_bytes(
        &self,
        mut data: &[u8],
        stop: Option<&OwnedHandle>,
        deadline: Instant,
    ) -> io::Result<()> {
        while !data.is_empty() {
            let size = self.overlapped(stop, remaining(deadline)?, |operation| unsafe {
                WriteFile(
                    self.0.as_raw_handle(),
                    data.as_ptr(),
                    data.len() as u32,
                    null_mut(),
                    operation,
                )
            })? as usize;
            if size == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            data = &data[size..];
        }
        Ok(())
    }

    fn overlapped(
        &self,
        stop: Option<&OwnedHandle>,
        timeout: u32,
        submit: impl FnOnce(*mut OVERLAPPED) -> i32,
    ) -> io::Result<u32> {
        let completion = event()?;
        let mut operation = OVERLAPPED {
            hEvent: completion.as_raw_handle(),
            ..Default::default()
        };
        let mut size = 0;
        let pending = submit(&mut operation) == 0;
        if pending {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
            let handles = [
                completion.as_raw_handle(),
                stop.map_or(null_mut(), AsRawHandle::as_raw_handle),
            ];
            let status = unsafe {
                WaitForMultipleObjects(
                    if stop.is_some() { 2 } else { 1 },
                    handles.as_ptr(),
                    0,
                    timeout,
                )
            };
            if status != WAIT_OBJECT_0 {
                let error = match status {
                    WAIT_FAILED => io::Error::last_os_error(),
                    WAIT_TIMEOUT => io::ErrorKind::TimedOut.into(),
                    _ => io::ErrorKind::Interrupted.into(),
                };
                // Cancellation is asynchronous. Keep the operation and I/O buffer alive until it completes.
                unsafe {
                    CancelIoEx(self.0.as_raw_handle(), &operation);
                    GetOverlappedResult(self.0.as_raw_handle(), &operation, &mut size, 1);
                }
                return Err(error);
            }
        }
        if unsafe { GetOverlappedResult(self.0.as_raw_handle(), &operation, &mut size, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(size)
    }
}

fn remaining(deadline: Instant) -> io::Result<u32> {
    deadline
        .checked_duration_since(Instant::now())
        .map(|remaining| remaining.as_millis().max(1) as u32)
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

fn event() -> io::Result<OwnedHandle> {
    owned(unsafe { CreateEventW(null(), 1, 0, null()) })
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn signaled(event: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(event.as_raw_handle(), 0) == WAIT_OBJECT_0 }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

struct WindowsAllocation(*mut c_void);

impl Drop for WindowsAllocation {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn user_descriptor() -> io::Result<WindowsAllocation> {
    let descriptor = wide(&format!("D:P(A;;GA;;;{})", current_user_sid()?));
    let mut native = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            descriptor.as_ptr(),
            SDDL_REVISION_1,
            &mut native,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(WindowsAllocation(native))
}

fn current_user_sid() -> io::Result<String> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(token)?;
    let mut length = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut length);
    }
    if (length as usize) < size_of::<TOKEN_USER>() {
        return Err(io::Error::last_os_error());
    }
    // Pointer-sized storage has the TOKEN_USER alignment. The SID lives in this buffer.
    let mut user = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    sid_string(sid)
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut printable = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut printable) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let printable = WindowsAllocation(printable.cast());
    // ConvertSidToStringSidW returns a NUL-terminated UTF-16 SID string.
    let sid_chars = unsafe {
        let data = printable.0.cast::<u16>();
        let length = (0..).find(|index| *data.add(*index) == 0).unwrap();
        std::slice::from_raw_parts(data, length)
    };
    Ok(String::from_utf16_lossy(sid_chars))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, GetAce};

    #[test]
    fn kernel_pipe_dacl_grants_only_the_current_user() {
        let pipe = Pipe::listen(&Endpoint::create().unwrap()).unwrap();
        let mut dacl = null_mut();
        let mut descriptor = null_mut();
        let result = unsafe {
            GetSecurityInfo(
                pipe.0.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(result, ERROR_SUCCESS);
        let _descriptor = WindowsAllocation(descriptor);
        assert!(!dacl.is_null());
        assert_eq!(unsafe { (*dacl).AceCount }, 1);
        let mut ace = null_mut();
        assert_ne!(unsafe { GetAce(dacl, 0, &mut ace) }, 0);
        let ace = unsafe { &mut *ace.cast::<ACCESS_ALLOWED_ACE>() };
        assert_eq!(ace.Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
        let actual = sid_string((&mut ace.SidStart as *mut u32).cast()).unwrap();
        assert!(actual == current_user_sid().unwrap());
    }
}
