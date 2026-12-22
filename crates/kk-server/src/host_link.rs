//! One bounded request and reply. No HTTP, network port or user-provided endpoint.
use anyhow::{ensure, Context, Result};
use kk_core::host::{Reply, Request, MAX_PACKET};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::{timeout, Duration},
};

pub const SOCKET: &str = "/run/kodokuru-host.sock";
/// A foreground helper uses the Linux abstract namespace. This address goes
/// away with the listener and creates no file. Authenticate both endpoints.
pub const LOCAL: &str = "\0kodokuru-host-v1";

pub async fn exchange(req: Request) -> Result<Reply> {
    timeout(Duration::from_secs(3), async {
        let address = if std::path::Path::new(SOCKET).try_exists()? {
            SOCKET
        } else {
            LOCAL
        };
        let mut stream = UnixStream::connect(address)
            .await
            .context("Host service unavailable")?;
        ensure!(
            stream.peer_cred()?.uid() == 0,
            "The host service must be owned by root"
        );
        let packet = serde_json::to_vec(&req)?;
        ensure!(packet.len() <= MAX_PACKET as usize, "Request too large");
        stream.write_all(&packet).await?;
        stream.shutdown().await?;
        let mut response = Vec::with_capacity(MAX_PACKET as usize);
        stream
            .take(MAX_PACKET + 1)
            .read_to_end(&mut response)
            .await?;
        ensure!(response.len() <= MAX_PACKET as usize, "Reply too large");
        Ok(serde_json::from_slice(&response)?)
    })
    .await
    .context("Host service timed out")?
}

pub fn account() -> Result<u32> {
    let mut user = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    let mut buf = vec![0u8; 16384];
    // SAFETY: the name is terminated and the result and buffer remain valid
    // through getpwnam_r. Only the numeric uid escapes this function.
    unsafe {
        let rc = libc::getpwnam_r(
            c"kodokuru".as_ptr(),
            user.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut found,
        );
        ensure!(
            rc == 0 && !found.is_null(),
            "A dedicated kodokuru account is required"
        );
        ensure!(
            (*found).pw_uid != 0,
            "The kodokuru account must have its own non-root UID"
        );
        Ok((*found).pw_uid)
    }
}

/// Use the kernel identity even if the launch environment has no USER.
pub fn is_service_account() -> bool {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    uid != 0 && account().is_ok_and(|id| id == uid)
}
