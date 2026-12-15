use crate::SettingsWindow;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, rc::Rc, time::Duration};
use tokio::{
    runtime::Handle,
    sync::mpsc,
    task::AbortHandle,
};

#[derive(Default)]
struct Session {
    endpoint: Option<SharedString>,
    history: Vec<Value>,
    task: Option<AbortHandle>,
    stopped: bool,
}

enum Event {
    Token(String),
    Finished(Result<(), String>),
}

fn selected_endpoint(w: &SettingsWindow) -> Option<SharedString> {
    let index = usize::try_from(w.get_chat_index()).ok()?;
    w.get_chat_endpoints().row_data(index)
}

pub fn refresh(w: &SettingsWindow) {
    let previous = selected_endpoint(w);

    let rows = w.get_neuronet_rows()
        .iter()
        .filter(|row| row.enabled && row.kind.as_str() == "API")
        .filter(|row| {
            reqwest::Url::parse(row.endpoint.as_str())
                .map(|url| {
                    matches!(
                        url.path().trim_end_matches('/'),
                        "/v1/models" | "/v1/chat/completions"
                    )
                })
                .unwrap_or(false)
        })
        .collect::<Vec<_>>();

    let names = rows.iter()
        .map(|row| row.name.clone())
        .collect::<Vec<_>>();

    let endpoints = rows.iter()
        .map(|row| row.endpoint.clone())
        .collect::<Vec<_>>();

    let index = previous.as_ref()
        .and_then(|old| endpoints.iter().position(|e| e == old))
        .or_else(|| (!endpoints.is_empty()).then_some(0));

    let next = index.and_then(|i| endpoints.get(i)).cloned();

    w.set_chat_targets(ModelRc::new(VecModel::from(names)));
    w.set_chat_endpoints(ModelRc::new(VecModel::from(endpoints)));
    w.set_chat_index(index.map(|i| i as i32).unwrap_or(-1));

    if previous != next {
        w.invoke_chat_reset();
    }
}

async fn generate(
    client: reqwest::Client,
    endpoint: String,
    messages: Vec<Value>,
    tx: &mpsc::UnboundedSender<Event>,
) -> Result<(), String> {
    let mut url = reqwest::Url::parse(&endpoint)
        .map_err(|e| e.to_string())?;

    url.set_query(None);
    url.set_fragment(None);
    url.set_path("/v1/models");

    let models: Value = client.get(url.clone())
        .send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| e.to_string())?
        .json().await.map_err(|e| e.to_string())?;

    let model = models["data"].as_array()
        .and_then(|items| {
            items.iter().find_map(|item| item["id"].as_str())
        })
        .ok_or("No model available")?
        .to_owned();

    url.set_path("/v1/chat/completions");

    let mut response = client.post(url)
        .json(&json!({
            "model": model,
            "messages": messages,
            "stream": true,
            "max_tokens": 512
        }))
        .send().await.map_err(|e| e.to_string())?;

    let status = response.status();

    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(format!(
            "HTTP {status}: {}",
            body.chars().take(500).collect::<String>()
        ));
    }

    let mut pending = Vec::<u8>::new();

    while let Some(chunk) = response.chunk()
        .await.map_err(|e| e.to_string())?
    {
        pending.extend_from_slice(&chunk);

        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line = pending.drain(..=end).collect::<Vec<_>>();

            let line = std::str::from_utf8(&line)
                .map_err(|e| e.to_string())?;

            let Some(data) = line.trim().strip_prefix("data:") else {
                continue;
            };

            let data = data.trim();

            if data == "[DONE]" {
                return Ok(());
            }

            let value: Value = serde_json::from_str(data)
                .map_err(|e| e.to_string())?;

            if let Some(error) = value["error"]["message"].as_str() {
                return Err(error.to_owned());
            }

            if let Some(token) =
                value["choices"][0]["delta"]["content"].as_str()
                && !token.is_empty()
                    && tx.send(Event::Token(token.to_owned())).is_err()
                {
                    return Ok(());
                }
        }
    }

    Err("Connection closed before completion".into())
}

pub fn attach(
    w: &SettingsWindow,
    runtime: Handle,
) -> Result<(), reqwest::Error> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;

    let session = Rc::new(RefCell::new(Session::default()));

    let weak = w.as_weak();
    let state = session.clone();

    w.on_chat_reset(move || {
        let Some(w) = weak.upgrade() else { return; };
        if w.get_chat_busy() { return; }

        *state.borrow_mut() = Session::default();

        w.set_chat_history("".into());
        w.set_chat_input("".into());
        w.set_chat_status("".into());
    });

    let weak = w.as_weak();
    let state = session.clone();

    w.on_chat_stop(move || {
        let mut state = state.borrow_mut();

        if let Some(task) = state.task.take() {
            state.stopped = true;
            task.abort();

            if let Some(w) = weak.upgrade() {
                w.set_chat_status("Stopping...".into());
            }
        }
    });

    let weak = w.as_weak();
    let state = session.clone();

    w.on_chat_send(move || {
        let Some(w) = weak.upgrade() else { return; };
        if w.get_chat_busy() { return; }

        let Some(endpoint) = selected_endpoint(&w) else {
            w.set_chat_status("Select a neuronet".into());
            return;
        };

        let prompt = w.get_chat_input().trim().to_owned();
        if prompt.is_empty() { return; }

        let name = w.get_chat_targets()
            .row_data(w.get_chat_index() as usize)
            .unwrap_or_else(|| "Assistant".into());

        let mut current = state.borrow_mut();

        if current.endpoint.as_ref() != Some(&endpoint) {
            current.history.clear();
            current.endpoint = Some(endpoint.clone());
            w.set_chat_history("".into());
        }

        current.stopped = false;

        let user = json!({"role": "user", "content": prompt});
        let mut messages = current.history.clone();
        messages.push(user.clone());

        let previous = w.get_chat_history();
        let base = format!(
            "{}{}You\n{}\n\n{}\n",
            previous,
            if previous.is_empty() { "" } else { "\n\n" },
            prompt,
            name
        );

        w.set_chat_history(base.clone().into());
        w.set_chat_input("".into());
        w.set_chat_busy(true);
        w.set_chat_status("Generating...".into());

        let (tx, mut rx) = mpsc::unbounded_channel();

        let client = client.clone();
        let task = runtime.spawn(async move {
            let result = generate(
                client, endpoint.to_string(), messages, &tx
            ).await;

            let _ = tx.send(Event::Finished(result));
        });

        current.task = Some(task.abort_handle());
        drop(current);

        let weak = w.as_weak();
        let state = state.clone();

        let error_state = state.clone();
        let ui_task = slint::spawn_local(async move {
            let mut answer = String::new();
            let mut result = None;

            while let Some(event) = rx.recv().await {
                match event {
                    Event::Token(token) => {
                        answer.push_str(&token);

                        if let Some(w) = weak.upgrade() {
                            w.set_chat_history(
                                format!("{base}{answer}").into()
                            );
                        }
                    }

                    Event::Finished(value) => {
                        result = Some(value);
                        break;
                    }
                }
            }

            let mut state = state.borrow_mut();
            let stopped = state.stopped;

            state.task = None;
            state.stopped = false;

            if !answer.is_empty() {
                state.history.push(user);
                state.history.push(json!({
                    "role": "assistant",
                    "content": answer
                }));
            }

            if let Some(w) = weak.upgrade() {
                w.set_chat_busy(false);

                let status = if stopped {
                    "Stopped".to_owned()
                } else {
                    match result {
                        Some(Ok(())) => "Ready".into(),
                        Some(Err(error)) => error,
                        None => "Connection closed".into(),
                    }
                };

                w.set_chat_status(status.into());
            }
        });

        if let Err(error) = ui_task {
            if let Some(task) = error_state.borrow_mut().task.take() {
                task.abort();
            }
            w.set_chat_busy(false);
            w.set_chat_status(error.to_string().into());
        }
    });

    Ok(())
}
