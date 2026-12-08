use std::time::{Duration, Instant};

use loker_core::api::{CONTRACT_VERSION, RoleEnrichReport};
use loker_core::classify::{self, RoleAnswer};
use loker_core::store::Store;
use serde_json::{Value, json};

use crate::HttpClient;

const PARALLEL: usize = 16;
const FLUSH_EVERY: usize = 64;
const FLUSH_INTERVAL: Duration = Duration::from_secs(15);
const TIMEOUT: Duration = Duration::from_secs(60);

pub async fn enrich_roles(
    store: &Store,
    client: &HttpClient,
    model: &str,
    path: &str,
    key: &str,
    limit: usize,
    escalate_below: Option<f64>,
) -> anyhow::Result<RoleEnrichReport> {
    let url = crate::url("https://openrouter.ai", path);
    let questions = store.role_questions(model, limit, escalate_below).await?;
    let todo = questions.ask;
    let question = classify::question();
    let mut report = RoleEnrichReport {
        contract_version: CONTRACT_VERSION,
        model: model.into(),
        asked: todo.len() as u32,
        local_kept: questions.local_kept,
        ..Default::default()
    };
    let mut pending = todo.into_iter();
    let mut in_flight = tokio::task::JoinSet::new();
    let spawn_one = |set: &mut tokio::task::JoinSet<_>, (cache_key, state): (String, Value)| {
        let (client, url, model, key, question) = (
            client.clone(),
            url.clone(),
            model.to_string(),
            key.to_string(),
            question.clone(),
        );
        set.spawn(async move {
            let r = ask(&client, &url, &model, &key, &state, &question).await;
            (cache_key, r)
        });
    };
    for item in pending.by_ref().take(PARALLEL) {
        spawn_one(&mut in_flight, item);
    }
    let mut buffered = Vec::new();
    let mut last_flush = Instant::now();
    while let Some(done) = in_flight.join_next().await {
        if let Some(item) = pending.next() {
            spawn_one(&mut in_flight, item);
        }
        match done? {
            (cache_key, Ok((answer, cost))) => {
                report.answered += 1;
                report.cost_usd += cost;
                buffered.push((cache_key, answer));
                if buffered.len() >= FLUSH_EVERY || last_flush.elapsed() >= FLUSH_INTERVAL {
                    store.save_role_answers(&buffered).await?;
                    buffered.clear();
                    last_flush = Instant::now();
                }
            }
            (_, Err(e)) => {
                report.failed += 1;
                if report.errors.len() < 5 {
                    report.errors.push(format!("{e:#}"));
                }
            }
        }
    }
    store.save_role_answers(&buffered).await?;
    if report.answered > 0 {
        report.reclassified = store.reclassify_active_roles().await?;
    }
    Ok(report)
}

async fn ask(
    client: &HttpClient,
    url: &str,
    model: &str,
    key: &str,
    state: &Value,
    question: &Value,
) -> anyhow::Result<(RoleAnswer, f64)> {
    let body = json!({ "model": model, "state": state, "questions": question });
    let auth = format!("Bearer {key}");
    let resp = crate::post_json(client, url, ("authorization", &auth), &body, TIMEOUT).await?;
    parse_answer(model, &resp)
}

pub fn parse_answer(model: &str, resp: &Value) -> anyhow::Result<(RoleAnswer, f64)> {
    let a = &resp["answers"]["role"];
    let mut probabilities: Vec<(String, f64)> = a["probabilities"]
        .as_object()
        .map(|p| {
            p.iter()
                .filter_map(|(k, v)| v.as_f64().map(|v| (k.clone(), v)))
                .collect()
        })
        .unwrap_or_default();
    probabilities.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
    let choice = a["choice"]
        .as_str()
        .or_else(|| probabilities.first().map(|(k, _)| k.as_str()))
        .ok_or_else(|| anyhow::anyhow!("no choice or probabilities in the answer"))?
        .to_string();
    let confidence = probabilities
        .iter()
        .find(|(k, _)| *k == choice)
        .map_or(0.0, |(_, p)| *p);
    probabilities.truncate(3);
    let cost = resp["usage"]["cost"].as_f64().unwrap_or(0.0);
    Ok((
        RoleAnswer {
            model: model.to_string(),
            choice,
            confidence,
            top: probabilities,
        },
        cost,
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn an_answer_is_its_choice_or_its_likeliest_role() {
        let explicit = json!({
            "model": "cloudflare/clef-2026-11",
            "answers": { "role": {
                "choice": "backend",
                "probabilities": { "data": 0.05, "backend": 0.6, "frontend": 0.2, "devops": 0.15 }
            }},
            "usage": { "cost": 0.0002 }
        });
        let (a, cost) = super::parse_answer("cloudflare/clef", &explicit).unwrap();
        assert_eq!(
            (a.model.as_str(), a.choice.as_str(), a.confidence, cost),
            ("cloudflare/clef", "backend", 0.6, 0.0002)
        );
        assert_eq!(
            a.top,
            [
                ("backend".to_string(), 0.6),
                ("frontend".to_string(), 0.2),
                ("devops".to_string(), 0.15)
            ]
        );

        let implicit = json!({ "answers": { "role": {
            "probabilities": { "qa": 0.4, "design": 0.4, "sales": 0.2 }
        }}});
        let (a, cost) = super::parse_answer("google/gemini-decision-1", &implicit).unwrap();
        assert_eq!(
            (a.choice.as_str(), a.confidence, cost),
            ("design", 0.4, 0.0)
        );

        let empty = json!({ "answers": { "role": {} }, "usage": { "cost": 0.0001 } });
        assert!(super::parse_answer("cloudflare/clef-flash", &empty).is_err());
    }
}
