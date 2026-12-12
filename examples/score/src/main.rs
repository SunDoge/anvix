use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::Command,
    time::{Duration, Instant},
};
unsafe extern "C" {
    fn predict(x: *const f32) -> f32;
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut client = Command::new("dotnet")
        .arg(env!("CLIENT"))
        .arg(listener.local_addr()?.port().to_string())
        .spawn()?;
    let start = Instant::now();
    let mut socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if start.elapsed() > Duration::from_secs(10) || client.try_wait()?.is_some() {
                    let _ = client.kill();
                    let _ = client.wait();
                    return Err("client did not connect".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    };
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&socket).read_line(&mut line)?;
    let x: [f32; 3] = line
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| "expected three floats")?;
    // SAFETY: predict reads exactly three floats synchronously.
    writeln!(socket, "{}", unsafe { predict(x.as_ptr()) })?;
    if !client.wait()?.success() {
        return Err("client failed".into());
    }
    Ok(())
}
