//! Only the desktop session can read envelopes, acknowledge imports or rotate a writer.
use super::*;

fn hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Coordinator {
    pub(super) fn capture(&self, b: &V, auth: &str, ip: &str) -> Res<Response> {
        if !self.rate(&format!("drop-ip:{}", Self::ip_id(ip)), 120)? {
            return reject_rate_limited(60);
        }
        let Some(v) = b["vault"].as_str().filter(|s| id(s)) else {
            return reject(401);
        };
        let head = self.get(&format!("desktop:{v}"))?;
        if auth.len() != 43
            || !head["verifier"]
                .as_str()
                .is_some_and(|expected| ct_eq(&digest(auth.as_bytes()), expected))
            || b["epoch"] != head["epoch"]
        {
            return reject(401);
        }
        if !self.rate(&format!("drop:{v}"), 60)? {
            return reject_rate_limited(60);
        }
        let Some(n) = b["id"].as_str().filter(|s| id(s)) else {
            return reject(400);
        };
        let Some(data) = b["ciphertext"].as_str() else {
            return reject(400);
        };
        if b.as_object().map_or(0, |o| o.len()) != 4
            || !B64
                .decode(data)
                .is_ok_and(|raw| (40..=512 * 1024 + 40).contains(&raw.len()))
        {
            return reject(400);
        }
        let key = format!("capture:{v}:{n}");
        let checksum = digest(data.as_bytes());
        let mut previous = self.get(&key)?;
        if previous.is_null() {
            previous = self.get(&format!("receipt:{v}:{n}"))?;
        }
        if previous.is_null() {
            let full = self
                .sql(
                    "SELECT '1' AS v FROM kv WHERE k GLOB ? LIMIT 1 OFFSET 499",
                    vec![format!("capture:{v}:*").into()],
                )?
                .to_array::<Row>()?;
            if !full.is_empty() {
                return reject(507);
            }
            self.put(
                &key,
                json!({"id":n,"vault":v,"epoch":b["epoch"],"ciphertext":data,"digest":checksum}),
                3153600000,
            )?;
            self.notify_vault_change(v, "capture", 0);
        } else if previous["digest"] != checksum {
            return reject(409);
        }
        ok(json!({"id":n,"status":if previous["done"]==true {"merged"}else{"queued"}}))
    }

    pub(super) fn desktop(
        &self,
        v: &str,
        action: &str,
        method: Method,
        b: &V,
        device: &str,
    ) -> Res<Response> {
        let key = format!("desktop:{v}");
        let mut head = self.get(&key)?;
        match (action, method) {
            ("desktop", Method::Get) => {
                if head.is_null() {
                    head = json!({});
                }
                let rows=self.sql("SELECT json_remove(v,'$.digest') AS v FROM kv WHERE k GLOB ? ORDER BY rowid LIMIT 4",vec![format!("capture:{v}:*").into()])?
                    .to_array::<Row>()?;
                head["pending"] = V::Array(
                    rows.iter()
                        .map(|r| serde_json::from_str(&r.v))
                        .collect::<std::result::Result<Vec<_>, _>>()?,
                );
                ok(head)
            }
            ("desktop", Method::Put) => {
                if b["base"] != head["revision"] {
                    return reject(409);
                }
                if !b["epoch"].as_str().is_some_and(id)
                    || !b["verifier"].as_str().is_some_and(hash)
                    || !b["profile"].as_str().is_some_and(hash)
                {
                    return reject(400);
                }
                let next = json!({"epoch":b["epoch"],"verifier":b["verifier"],"profile":b["profile"],"revision":token()});
                self.put(&key, next.clone(), 3153600000)?;
                // A layout-only write has no note operation to wake other devices.
                self.notify_vault_change(v, device, 0);
                ok(next)
            }
            ("quarantine", Method::Post) => {
                let n = text(b, "id")?;
                ensure!(id(n), "invalid id");
                let key = format!("capture:{v}:{n}");
                let item = self.get(&key)?;
                if !item.is_null() {
                    self.put(&format!("quarantine:{v}:{n}"), item, 604800)?;
                    self.sql("DELETE FROM kv WHERE k=?", vec![key.into()])?;
                }
                ok(json!({}))
            }
            ("captured", Method::Post) => {
                let n = text(b, "id")?;
                let object = text(b, "object")?;
                ensure!(id(n) && id(object), "invalid receipt");
                let key = format!("capture:{v}:{n}");
                let item = self.get(&key)?;
                if self.get(&format!("receipt:{v}:{n}"))?["done"] == true {
                    return ok(json!({}));
                }
                let committed = self
                    .sql(
                        "SELECT v FROM changes WHERE vault=? AND op=? AND obj=? AND rev=1",
                        vec![v.into(), n.into(), object.into()],
                    )?
                    .to_array::<Row>()?;
                if item.is_null() || committed.is_empty() {
                    return reject(409);
                }
                self.put(
                    &format!("receipt:{v}:{n}"),
                    json!({"digest":item["digest"],"done":true}),
                    3153600000,
                )?;
                self.sql("DELETE FROM kv WHERE k=?", vec![key.into()])?;
                ok(json!({}))
            }
            _ => reject(404),
        }
    }
}
