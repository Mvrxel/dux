use super::{Client, Result};
use dux_protocol::{
    Definition, HistoryPage, Launch, SaveWorkflow, SearchHit, Task, TaskControl, Topic,
};

pub struct Tasks<'a> {
    client: &'a Client,
    space: i64,
}
impl Client {
    pub fn tasks(&self, space: i64) -> Tasks<'_> {
        Tasks {
            client: self,
            space,
        }
    }
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_@".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl Tasks<'_> {
    fn path(&self, path: &str) -> String {
        format!("spaces/{}/{path}", self.space)
    }
    pub fn list(&self) -> Result<Vec<Task>> {
        self.client.get_json(&self.path("tasks"))
    }
    pub fn get(&self, id: i64) -> Result<Task> {
        self.client.get_json(&self.path(&format!("tasks/{id}")))
    }
    pub fn history(&self, id: i64, after: i64) -> Result<HistoryPage> {
        self.client
            .get_json(&self.path(&format!("tasks/{id}/history?after={after}")))
    }
    pub fn follow(
        &self,
        id: i64,
        update: impl FnMut(Task) -> Result<()>,
        stop: impl FnMut() -> bool,
    ) -> Result<()> {
        self.client
            .stream(&self.path(&format!("tasks/{id}/events")), update, stop)
    }
    pub fn steer(&self, id: i64, command: &TaskControl) -> Result<Task> {
        self.client
            .post_json(&self.path(&format!("tasks/{id}/steer")), command)
    }
    pub fn cancel(&self, id: i64, command: &TaskControl) -> Result<Task> {
        self.client
            .post_json(&self.path(&format!("tasks/{id}/cancel")), command)
    }
    pub fn resume(&self, id: i64, command: &TaskControl) -> Result<Task> {
        self.client
            .post_json(&self.path(&format!("tasks/{id}/resume")), command)
    }
    pub fn topics(&self) -> Result<Vec<Topic>> {
        self.client.get_json(&self.path("topics"))
    }
    pub fn topic(&self, id: i64) -> Result<Topic> {
        self.client.get_json(&self.path(&format!("topics/{id}")))
    }
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        self.client
            .get_json(&self.path(&format!("search?q={}", encode(query))))
    }
    pub fn capabilities(&self) -> Result<serde_json::Value> {
        self.client.get_json(&self.path("capabilities"))
    }
    pub fn automations(&self) -> Result<dux_protocol::Automations> {
        self.client.get_json(&self.path("automations"))
    }

    pub fn workflows(&self) -> Result<Vec<String>> {
        self.client.get_json(&self.path("workflows"))
    }
    pub fn workflow(&self, name: &str) -> Result<Definition> {
        self.client
            .get_json(&self.path(&format!("workflows/{}", encode(name))))
    }
    pub fn save(&self, input: &SaveWorkflow) -> Result<String> {
        self.client.post_json(&self.path("workflows"), input)
    }
    pub fn launch(&self, name: &str, input: &Launch) -> Result<Task> {
        self.client.post_json(
            &self.path(&format!("workflows/{}/runs", encode(name))),
            input,
        )
    }
}
