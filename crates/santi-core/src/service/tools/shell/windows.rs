use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    time::Duration,
};
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
            JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
            TerminateJobObject,
        },
        Threading::{
            CREATE_SUSPENDED, GetProcessIdOfThread, OpenProcess, OpenThread,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, ResumeThread,
            THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, WaitForSingleObject,
        },
    },
};

pub(super) struct Tree {
    job: OwnedHandle,
    members: Vec<OwnedHandle>,
    total: u32,
}

impl Tree {
    pub(super) fn prepare(command: &mut Command) -> io::Result<Self> {
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let tree = Self {
            job: unsafe { OwnedHandle::from_raw_handle(job) },
            members: Vec::new(),
            total: 0,
        };
        tree.limits(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        command.creation_flags(CREATE_SUSPENDED);
        Ok(tree)
    }

    fn limits(&self, flags: u32) -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        let ok = unsafe {
            SetInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        checked(ok)
    }

    fn release(&self) -> io::Result<()> {
        self.limits(0)
    }

    pub(super) fn launch(&self, child: &Child) -> io::Result<()> {
        let process = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("missing shell handle"))?;
        checked(unsafe { AssignProcessToJobObject(self.job.as_raw_handle(), process) })?;
        let id = child
            .id()
            .ok_or_else(|| io::Error::other("missing shell ID"))?;
        resume(id)
    }

    pub(super) fn terminate(&mut self) -> io::Result<()> {
        let snapshot = self.snapshot();
        checked(unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) })?;
        snapshot
    }

    fn snapshot(&mut self) -> io::Result<()> {
        let counts = self.counts()?;
        self.total = counts.TotalProcesses;
        let offset = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / size_of::<usize>();
        let mut data = vec![0usize; offset + (counts.ActiveProcesses as usize).max(1)];
        let bytes = size_of_val(data.as_slice())
            .try_into()
            .map_err(|_| io::Error::other("shell job too large"))?;
        let list = data.as_mut_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        checked(unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                list.cast(),
                bytes,
                ptr::null_mut(),
            )
        })?;
        let listed = unsafe { (*list).NumberOfProcessIdsInList };
        if listed != counts.ActiveProcesses
            || listed != unsafe { (*list).NumberOfAssignedProcesses }
        {
            return Err(io::Error::other(
                "shell job membership changed during enumeration",
            ));
        }
        for &id in &data[offset..offset + listed as usize] {
            let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
            let raw = unsafe { OpenProcess(rights, 0, id as u32) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let member = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut owned = 0;
            checked(unsafe { IsProcessInJob(raw, self.job.as_raw_handle(), &mut owned) })?;
            if owned == 0 {
                return Err(io::Error::other("shell job membership changed"));
            }
            self.members.push(member);
        }
        Ok(())
    }

    pub(super) async fn settle(&self, interrupted: bool) -> Result<(), String> {
        if interrupted {
            self.empty()
                .await
                .map_err(|error| format!("cannot confirm shell job shutdown: {error}"))
        } else {
            self.release()
                .map_err(|error| format!("cannot release shell job: {error}"))
        }
    }

    fn counts(&self) -> io::Result<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION> {
        let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                ptr::from_mut(&mut counts).cast(),
                size_of_val(&counts) as u32,
                ptr::null_mut(),
            )
        };
        checked(ok)?;
        Ok(counts)
    }

    async fn empty(&self) -> io::Result<()> {
        for member in &self.members {
            loop {
                match unsafe { WaitForSingleObject(member.as_raw_handle(), 0) } {
                    WAIT_OBJECT_0 => break,
                    WAIT_TIMEOUT => tokio::time::sleep(Duration::from_millis(5)).await,
                    _ => return Err(io::Error::last_os_error()),
                }
            }
        }
        loop {
            let counts = self.counts()?;
            if counts.TotalProcesses != self.total {
                return Err(io::Error::other(
                    "shell job gained a process during termination",
                ));
            }
            if counts.ActiveProcesses == 0 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

fn resume(id: u32) -> io::Result<()> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    checked(unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) })?;
    while entry.th32OwnerProcessID != id {
        checked(unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) })?;
    }
    let rights = THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION;
    let raw = unsafe { OpenThread(rights, 0, entry.th32ThreadID) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
    if unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } != id {
        return Err(io::Error::other("shell thread ownership changed"));
    }
    match unsafe { ResumeThread(thread.as_raw_handle()) } {
        1 => Ok(()),
        u32::MAX => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other("unexpected shell thread suspension count")),
    }
}

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) async fn cleanup(child: &mut Child, error: io::Error) -> super::Outcome {
    let cleanup = tokio::time::timeout(Duration::from_secs(1), child.kill()).await;
    super::Outcome::Unknown(format!(
        "shell job launch failed: {error}; child cleanup: {cleanup:?}; partial external effects remain possible"
    ))
}
