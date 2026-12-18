use super::{
    Client, IndexPhase,
    protocol::{self, Call, Incoming, Protocol},
    schema::Tool,
};
use fs_query::executor::Generation;
use serde_json::{Value, json};
use std::{collections::HashMap, io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    task::{AbortHandle, JoinSet},
    time::timeout,
};

const MAX_FRAME: usize = 64 * 1024;
const MAX_PENDING: usize = 8;
const MAX_WAIT: Duration = Duration::from_secs(45);

#[derive(Default)]
struct Frame {
    bytes: Vec<u8>,
    oversize: bool,
}

impl Frame {
    // The partial frame survives select! yielding to a completed worker.
    async fn read(
        &mut self,
        input: &mut BufReader<impl AsyncRead + Unpin>,
    ) -> io::Result<Option<Result<Value, ()>>> {
        loop {
            let chunk = input.fill_buf().await?;
            if chunk.is_empty() {
                return Ok(None);
            }
            let newline = chunk.iter().position(|&c| c == b'\n');
            let n = newline.unwrap_or(chunk.len());
            self.oversize |= self.bytes.len() + n > MAX_FRAME;
            if !self.oversize {
                self.bytes.extend_from_slice(&chunk[..n]);
            }
            input.consume(n + usize::from(newline.is_some()));
            if newline.is_some() {
                let packet = if self.oversize {
                    Err(())
                } else {
                    serde_json::from_slice::<Value>(&self.bytes).map_err(|_| ())
                };
                self.bytes.clear();
                self.oversize = false;
                return Ok(Some(packet));
            }
        }
    }
}

async fn send(output: &mut (impl AsyncWrite + Unpin), reply: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(reply)?;
    line.push(b'\n');
    timeout(Duration::from_secs(5), async {
        output.write_all(&line).await?;
        output.flush().await
    })
    .await?
}

struct Active {
    cancel: Arc<Generation>,
    task: AbortHandle,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.next();
        self.task.abort();
    }
}

struct Finished {
    id: Value,
    cancel: Arc<Generation>,
    reply: Value,
}

async fn run(client: Client, call: Call, cancel: Arc<Generation>) -> Finished {
    let Call {
        request,
        tool,
        args,
    } = call;
    let work = async {
        if (tool == Tool::Status || tool.needs_index())
            && client.backend.phase() == IndexPhase::Paused
        {
            // A hidden desktop does not poll for macOS permission changes.
            // Ask it on demand before waiting for the shared index to load.
            let probe = client.clone();
            let token = cancel.clone();
            tokio::task::spawn_blocking(move || probe.check_access(&token)).await??;
        }
        if tool.needs_index() {
            let mut phase = client.backend.phase.subscribe();
            phase
                .wait_for(|state| matches!(state, IndexPhase::Ready | IndexPhase::Paused))
                .await?;
        }
        let slot = if tool.search() || matches!(tool, Tool::Events | Tool::Denials) {
            Some(client.backend.search.clone().acquire_owned().await?)
        } else if tool.content() {
            Some(client.backend.files.clone().acquire_owned().await?)
        } else {
            None
        };
        let token = cancel.clone();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            client.execute(tool, &args, &token)
        })
        .await?
    };
    let reply = match timeout(MAX_WAIT, work).await {
        Ok(Ok(value)) => request.success(&value),
        Ok(Err(error)) => request.fail(&format!("{error:#}")),
        Err(_) => {
            cancel.next();
            request.fail("Request timed out. Check folira_status or narrow the request.")
        }
    };
    Finished {
        id: request.id,
        cancel,
        reply,
    }
}

pub(super) async fn serve(
    client: Client,
    input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let mut frame = Frame::default();
    let mut protocol = Protocol::new(client.access.clone());
    let mut pending = HashMap::<Value, Active>::new();
    let mut tasks = JoinSet::<Finished>::new();
    loop {
        tokio::select! {
            done=tasks.join_next(),if !tasks.is_empty()=>{
                match done.expect("pending task") {
                    Ok(done)=>{
                        if pending.get(&done.id).is_some_and(|active|Arc::ptr_eq(&active.cancel,&done.cancel)) {
                            pending.remove(&done.id);
                            send(&mut output,&done.reply).await?;
                        }
                    }
                    Err(e) if e.is_cancelled()=>(),
                    Err(e)=>return Err(io::Error::other(e)),
                }
            }
            packet=frame.read(&mut input)=>{
                let Some(packet)=packet? else {break};
                let Ok(packet)=packet else {
                    send(&mut output,&protocol::parse_error()).await?;
                    continue;
                };
                let message=if pending.contains_key(&packet["id"]) {
                    Incoming::Reply(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Duplicate active request ID."}}))
                } else {
                    protocol.receive(&packet)
                };
                match message {
                    Incoming::Reply(value)=>send(&mut output,&value).await?,
                    Incoming::Ignore=>(),
                    Incoming::Cancel(id)=>{pending.remove(&id);}
                    Incoming::Run(call)=>{
                        if tasks.len()>=MAX_PENDING {
                            send(&mut output,&call.request.fail("Too many outstanding calls.")).await?;
                            continue;
                        }
                        if let Some(token)=&call.request.progress && call.tool.needs_index() {
                            let note=json!({"jsonrpc":"2.0","method":"notifications/progress",
                                "params":{"progressToken":token,"progress":0,"message":if client.backend.phase()==IndexPhase::Ready {"Checking the index"} else {"Waiting for the Folira desktop index"}}});
                            send(&mut output,&note).await?;
                        }
                        let id=call.request.id.clone();
                        let cancel=Arc::new(Generation::default());
                        let task=tasks.spawn(run(client.clone(),call,cancel.clone()));
                        pending.insert(id,Active{cancel,task});
                    }
                }
            }
        }
    }
    Ok(())
}
