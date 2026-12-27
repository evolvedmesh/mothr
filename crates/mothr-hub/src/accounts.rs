//! The accounts of the agents that can have several (two Claude subscriptions): adding,
//! signing in, choosing one for a workspace and moving a chat to another.

use super::*;
use mothr_agents::{AccountRef, accounts as logins};

type AccountKey = (AgentKind, AccountId);

#[derive(Default)]
pub(crate) struct Accounts {
    /// The main account of each agent first (persisted to `accounts.json`).
    pub list: Vec<AgentAccount>,
    /// Where the models of each further account came from, and when.
    pub learned: BTreeMap<AccountId, Learned>,
    /// Sign-ins under way. The number tells one from the one that replaced it.
    sign_ins: HashMap<AccountKey, (u64, logins::SignIn)>,
    sign_in_count: u64,
}

/// `accounts.json`: no logins, those stay with the agent.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct SavedAccounts {
    accounts: Vec<AgentAccount>,
    learned: BTreeMap<AccountId, Learned>,
}

fn accounts_path() -> PathBuf {
    data_dir().join("accounts.json")
}

impl State {
    fn account(&self, agent: AgentKind, id: &str) -> anyhow::Result<&AgentAccount> {
        find_account(&self.accounts.list, agent, Some(id)).ok_or_else(|| anyhow::anyhow!("no such account"))
    }

    /// The models `agent` offers on an account.
    pub(crate) fn models_on(&self, agent: AgentKind, account: Option<&str>) -> &[ModelInfo] {
        find_account(&self.accounts.list, agent, account)
            .map(|a| a.models.as_slice())
            .filter(|m| !m.is_empty())
            .or_else(|| self.models.get(&agent).map(Vec::as_slice))
            .unwrap_or_default()
    }

    /// The account a new chat of `agent` runs on: the one asked for, else its workspace's. A
    /// workspace's account that is gone is the main one.
    pub(crate) fn account_for_new(&self, agent: AgentKind, asked: Option<AccountId>, workspace: Option<WorkspaceId>) -> anyhow::Result<Option<AccountId>> {
        if !agent.supports_accounts() {
            return Ok(None);
        }
        if let Some(id) = asked {
            return Ok(self.account(agent, &id)?.key());
        }
        let own = self.workspaces.iter().find(|w| Some(w.id) == workspace).and_then(|w| w.account.clone());
        Ok(own.filter(|id| self.account(agent, id).is_ok()))
    }
}

impl Hub {
    pub(crate) fn load_accounts(&self) {
        let saved: SavedAccounts = std::fs::read_to_string(accounts_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut list = vec![];
        for agent in AgentKind::ALL.into_iter().filter(|a| a.supports_accounts()) {
            let main = find_account(&saved.accounts, agent, None).cloned();
            list.push(main.unwrap_or_else(|| AgentAccount::new(MAIN_ACCOUNT, agent, "")));
            list.extend(saved.accounts.iter().filter(|a| a.agent == agent && !a.is_main()).cloned());
        }
        let mut st = self.state.write();
        st.accounts.list = list;
        st.accounts.learned = saved.learned;
    }

    /// Change the accounts under the lock, then save and broadcast them if that changed any.
    fn edit_accounts<T>(&self, f: impl FnOnce(&mut State) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut st = self.state.write();
        let before = st.accounts.list.clone();
        let out = f(&mut st)?;
        if st.accounts.list != before {
            self.save_accounts(&st);
            self.broadcast(HubEvent::Accounts { accounts: st.accounts.list.clone() });
        }
        Ok(out)
    }

    fn save_accounts(&self, st: &State) {
        // A sign-in doesn't outlive the hub.
        let accounts = st.accounts.list.iter().map(|a| AgentAccount { sign_in: None, ..a.clone() }).collect();
        save_json(&accounts_path(), &SavedAccounts { accounts, learned: st.accounts.learned.clone() });
    }

    fn edit_account(&self, agent: AgentKind, id: &str, f: impl FnOnce(&mut AgentAccount)) -> anyhow::Result<()> {
        self.edit_accounts(|st| {
            let a = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id).ok_or_else(|| anyhow::anyhow!("no such account"))?;
            f(a);
            Ok(())
        })
    }

    /// The folder with the login of an account; None for the agent's own.
    pub(crate) fn account_ref(&self, agent: AgentKind, account: Option<&str>) -> anyhow::Result<Option<AccountRef>> {
        let Some(id) = account.filter(|id| *id != MAIN_ACCOUNT) else { return Ok(None) };
        let st = self.state.read();
        let a = find_account(&st.accounts.list, agent, Some(id))
            .ok_or_else(|| anyhow::anyhow!("The {} account this chat ran on was removed. Switch the chat to another one to go on.", agent.short_name()))?;
        anyhow::ensure!(a.signed_in != Some(false), "{} isn't signed in. Sign in to it in Settings → Agents.", a.label());
        Ok(Some(AccountRef { id: id.into(), dir: account_dir(agent, id) }))
    }

    /// The Claude account that writes titles and commit messages for a chat: the chat's own, or
    /// for a chat with another agent its workspace's.
    pub(crate) fn helper_account(&self, id: SessionId) -> anyhow::Result<Option<AccountRef>> {
        let account = {
            let st = self.state.read();
            let meta = st.session(id).map(|s| &s.meta).ok_or_else(|| anyhow::anyhow!("no such session"))?;
            if meta.agent == AgentKind::ClaudeCode { meta.account.clone() } else { st.account_for_new(AgentKind::ClaudeCode, None, meta.workspace)? }
        };
        self.account_ref(AgentKind::ClaudeCode, account.as_deref())
    }

    /// Ask the agent who each account is signed in as.
    pub(crate) async fn refresh_accounts(&self) {
        let Some(program) = self.claude_program() else { return };
        let ids: Vec<AccountKey> = self.state.read().accounts.list.iter().filter(|a| a.sign_in.is_none()).map(|a| (a.agent, a.id.clone())).collect();
        for (agent, id) in ids {
            let (program, dir) = (program.clone(), (id != MAIN_ACCOUNT).then(|| account_dir(agent, &id)));
            let login = tokio::task::spawn_blocking(move || logins::login(&program, dir.as_deref())).await.ok().flatten();
            if let Some(login) = login {
                self.set_login(agent, &id, login);
            }
        }
    }

    fn set_login(&self, agent: AgentKind, id: &str, login: logins::Login) {
        let other = {
            let mut st = self.state.write();
            let Ok(a) = st.account(agent, id) else { return };
            let other = a.email.is_some() && (a.email != login.email || a.org_id != login.org_id);
            if other {
                // The limits shown are someone else's.
                let key = account_key(Some(id.into()));
                st.usage.retain(|_, u| u.provider != agent.provider() || u.account != key);
            }
            other
        };
        if other {
            match id {
                MAIN_ACCOUNT => self.usage.set_claude_pace(Default::default()),
                _ => self.usage.set_account_pace(id, Default::default()),
            }
        }
        let _ = self.edit_account(agent, id, |a| {
            a.signed_in = Some(login.signed_in);
            if login.signed_in {
                (a.email, a.org, a.org_id, a.plan) = (login.email, login.org, login.org_id, login.plan);
            }
        });
    }

    pub(crate) fn add_account(&self, agent: AgentKind, name: String) -> anyhow::Result<()> {
        anyhow::ensure!(agent.supports_accounts(), "{} can't have several accounts", agent.display_name());
        let id = new_entry_id().chars().filter(char::is_ascii_alphanumeric).take(12).collect::<String>();
        let mut account = AgentAccount::new(id.clone(), agent, clean_account_name(&name));
        account.signed_in = Some(false);
        self.edit_accounts(|st| {
            anyhow::ensure!(st.account(agent, &id).is_err(), "Couldn't make an account; try again");
            st.accounts.list.push(account);
            Ok(())
        })?;
        self.sign_in(agent, id)
    }

    pub(crate) fn rename_account(&self, agent: AgentKind, id: &str, name: &str) -> anyhow::Result<()> {
        self.edit_account(agent, id, |a| a.name = clean_account_name(name))
    }

    /// Start signing in to an account; a sign-in to it already under way starts over.
    pub(crate) fn sign_in(&self, agent: AgentKind, id: AccountId) -> anyhow::Result<()> {
        let program = self.claude_program().ok_or_else(|| anyhow::anyhow!("{} isn't available", agent.display_name()))?;
        let hub = self.me.upgrade().ok_or_else(|| anyhow::anyhow!("Mothr is shutting down"))?;
        self.edit_accounts(|st| {
            st.account(agent, &id)?;
            let key = (agent, id.clone());
            if let Some((_, old)) = st.accounts.sign_ins.remove(&key) {
                old.cancel();
            }
            st.accounts.sign_in_count += 1;
            let n = st.accounts.sign_in_count;
            let dir = (id != MAIN_ACCOUNT).then(|| account_dir(agent, &id));
            let (on_url, on_done) = ((hub.clone(), id.clone()), (hub.clone(), id.clone()));
            // Both wait for the lock held here, so they always find the sign-in noted below.
            let handle = logins::sign_in(
                &program,
                dir,
                move |url| on_url.0.sign_in_step(agent, &on_url.1, n, |s| s.url = Some(url)),
                move |result| on_done.0.signed_in(agent, on_done.1, n, result),
            )?;
            st.accounts.sign_ins.insert(key, (n, handle));
            if let Some(a) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id) {
                a.sign_in = Some(AccountSignIn::default());
            }
            Ok(())
        })
    }

    /// Note how sign-in `n` moved on, unless another has replaced it.
    fn sign_in_step(&self, agent: AgentKind, id: &str, n: u64, f: impl FnOnce(&mut AccountSignIn)) {
        let _ = self.edit_accounts(|st| {
            if st.accounts.sign_ins.get(&(agent, id.to_string())).is_some_and(|s| s.0 == n)
                && let Some(s) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id).and_then(|a| a.sign_in.as_mut())
            {
                f(s);
            }
            Ok(())
        });
    }

    fn signed_in(&self, agent: AgentKind, id: AccountId, n: u64, result: Result<logins::Login, String>) {
        let current = self.edit_accounts(|st| {
            let key = (agent, id.clone());
            if st.accounts.sign_ins.get(&key).is_none_or(|s| s.0 != n) {
                return Ok(false);
            }
            st.accounts.sign_ins.remove(&key);
            if let Some(a) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id) {
                a.sign_in = None;
            }
            Ok(true)
        });
        // Cancelled, or started over.
        if !matches!(current, Ok(true)) {
            return;
        }
        let login = match result {
            Ok(l) => l,
            Err(e) => {
                return self.broadcast(HubEvent::Toast { level: NoticeLevel::Warning, text: format!("{} sign-in didn't finish: {e}", agent.short_name()) });
            }
        };
        self.set_login(agent, &id, login);
        let (label, twin) = {
            let st = self.state.read();
            let Ok(a) = st.account(agent, &id) else { return };
            (a.label(), st.accounts.list.iter().find(|o| o.id != a.id && o.same_login(a)).map(AgentAccount::label))
        };
        let toast = match twin {
            Some(twin) => (NoticeLevel::Warning, format!("{label} is signed in to the same subscription as {twin}. To use another one, sign in again from a browser signed in to it.")),
            None => (NoticeLevel::Info, format!("Signed in to {label}")),
        };
        self.broadcast(HubEvent::Toast { level: toast.0, text: toast.1 });
        let Some(hub) = self.me.upgrade() else { return };
        self.rt.spawn(async move {
            hub.probe_accounts();
            // 0: never ask on our own.
            if hub.settings.read().usage_poll_secs > 0 {
                hub.refresh_usage(CLAUDE_USAGE_AGE_ASKED).await;
            }
        });
    }

    pub(crate) fn sign_in_code(&self, agent: AgentKind, id: &str, code: &str) -> anyhow::Result<()> {
        anyhow::ensure!(!code.trim().is_empty(), "Paste the code from the sign-in page");
        self.edit_accounts(|st| {
            let (_, handle) = st.accounts.sign_ins.get_mut(&(agent, id.to_string())).ok_or_else(|| anyhow::anyhow!("That sign-in is over. Start it again."))?;
            handle.code(code).map_err(|_| anyhow::anyhow!("That sign-in is over. Start it again."))?;
            if let Some(s) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id).and_then(|a| a.sign_in.as_mut()) {
                s.checking = true;
            }
            Ok(())
        })
    }

    pub(crate) fn cancel_sign_in(&self, agent: AgentKind, id: &str) -> anyhow::Result<()> {
        self.edit_accounts(|st| {
            if let Some((_, handle)) = st.accounts.sign_ins.remove(&(agent, id.to_string())) {
                handle.cancel();
            }
            if let Some(a) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id) {
                a.sign_in = None;
            }
            Ok(())
        })
    }

    /// End the sign-ins under way (the hub is going away).
    pub(crate) fn stop_sign_ins(&self) {
        for (_, (_, handle)) in self.state.write().accounts.sign_ins.drain() {
            handle.cancel();
        }
    }

    pub(crate) fn remove_account(&self, agent: AgentKind, id: AccountId) -> anyhow::Result<()> {
        anyhow::ensure!(id != MAIN_ACCOUNT, "That is {}'s own login; sign out of it with the CLI", agent.display_name());
        let label = self.state.read().account(agent, &id)?.label();
        let on_it = |s: &SessionState| s.meta.agent == agent && s.meta.account.as_ref() == Some(&id);
        anyhow::ensure!(!self.state.read().sessions.iter().any(|s| on_it(s) && s.meta.status.is_busy()), "A chat is working on {label}. Stop it first.");
        self.cancel_sign_in(agent, &id)?;
        let (running, used_by) = self.edit_accounts(|st| {
            st.accounts.list.retain(|a| a.agent != agent || a.id != id);
            st.accounts.learned.remove(&id);
            st.usage.retain(|_, u| u.provider != agent.provider() || u.account.as_ref() != Some(&id));
            let running: Vec<SessionId> = st.sessions.iter().filter(|s| on_it(s) && st.drivers.contains_key(&s.meta.id)).map(|s| s.meta.id).collect();
            for tx in running.iter().filter_map(|r| st.drivers.get(r)) {
                let _ = tx.send(SessionCommand::Shutdown);
            }
            Ok((running, st.workspaces.iter().any(|w| w.account.as_ref() == Some(&id))))
        })?;
        if used_by {
            self.edit_workspaces(|st| {
                for w in st.workspaces.iter_mut().filter(|w| w.account.as_ref() == Some(&id)) {
                    w.account = None;
                }
                Ok(())
            })?;
        }
        let hub = self.me.upgrade().ok_or_else(|| anyhow::anyhow!("Mothr is shutting down"))?;
        self.rt.spawn(async move {
            for r in running {
                hub.wait_for_exit(r).await;
            }
            if hub.state.read().agents.is_empty() {
                // The hub has just started and hasn't looked for the agents yet.
                let found = hub.detect_agents().await;
                hub.state.write().agents = found;
            }
            let (program, dir) = (hub.claude_program(), account_dir(agent, &id));
            let gone = tokio::task::spawn_blocking(move || logins::remove(program.as_deref(), &dir)).await.map_err(std::io::Error::other).and_then(|r| r);
            let toast = match gone {
                Ok(()) => (NoticeLevel::Info, format!("Removed {label} and its login")),
                Err(e) => (NoticeLevel::Error, format!("{label} is gone from Mothr, but its login couldn't be deleted: {e}")),
            };
            hub.broadcast(HubEvent::Toast { level: toast.0, text: toast.1 });
        });
        Ok(())
    }

    pub(crate) fn set_workspace_account(&self, id: WorkspaceId, account: Option<AccountId>) -> anyhow::Result<()> {
        let account = account_key(account);
        self.edit_workspaces(|st| {
            if let Some(a) = &account {
                anyhow::ensure!(st.accounts.list.iter().any(|x| x.id == *a), "no such account");
            }
            st.workspaces.iter_mut().find(|w| w.id == id).ok_or_else(|| anyhow::anyhow!("no such workspace"))?.account = account;
            Ok(())
        })
    }

    /// Move a chat to another account. The accounts share their transcripts, so the agent is
    /// started again on the new one with the same conversation.
    pub(crate) fn set_account(&self, id: SessionId, account: Option<AccountId>) -> anyhow::Result<()> {
        let account = account_key(account);
        let (meta, live, label) = {
            let st = self.state.read();
            let meta = st.session(id).map(|s| s.meta.clone()).ok_or_else(|| anyhow::anyhow!("no such session"))?;
            anyhow::ensure!(meta.agent.supports_accounts(), "{} can't have several accounts", meta.agent.display_name());
            let label = st.account(meta.agent, account.as_deref().unwrap_or(MAIN_ACCOUNT))?.label();
            (meta, st.drivers.get(&id).cloned(), label)
        };
        anyhow::ensure!(meta.parent.is_none(), "Subagents run on their orchestrator's account");
        if meta.account == account {
            return Ok(());
        }
        anyhow::ensure!(!meta.status.is_busy(), "Wait for the current turn to finish before switching accounts");
        self.account_ref(meta.agent, account.as_deref())?;
        let children: Vec<SessionId> = self.state.read().sessions.iter().filter(|s| s.meta.parent == Some(id)).map(|s| s.meta.id).collect();
        for c in std::iter::once(id).chain(children) {
            self.update_meta(c, |m| m.account = account.clone())?;
        }
        if !self.session(id).is_none_or(|s| s.entries.is_empty()) {
            let text = format!("Switched to {label}. The chat goes on there from the next message.");
            self.on_session_event(id, SessionEvent::Upsert { entry: Entry::Notice { id: new_entry_id(), level: NoticeLevel::Info, text } });
        }
        match live {
            Some(tx) => self.restart_resuming(id, tx),
            None => Ok(()),
        }
    }

    /// Learn the models of the further accounts: a plan can have others than the main one's.
    pub(crate) fn probe_accounts(self: &Arc<Self>) {
        let st = self.state.read();
        let wanted = st.accounts.list.iter().filter(|a| !a.is_main() && a.signed_in == Some(true)).filter_map(|a| {
            let install = st.agents.iter().find(|i| i.kind == a.agent)?;
            let current = !a.models.is_empty() && st.accounts.learned.get(&a.id).is_some_and(|l| models_current(l, install, Utc::now()));
            (!current).then(|| (install.clone(), AccountRef { id: a.id.clone(), dir: account_dir(a.agent, &a.id) }))
        });
        for (install, account) in wanted.collect::<Vec<_>>() {
            let hub = self.clone();
            self.rt.spawn(async move {
                let (models, _) = probe(&install, Some(account.clone())).await;
                if !models.is_empty() {
                    hub.cache_account_models(&mut hub.state.write(), install.kind, &account.id, install.version, models);
                }
            });
        }
    }

    pub(crate) fn cache_account_models(&self, st: &mut State, agent: AgentKind, id: &str, version: Option<String>, models: Vec<ModelInfo>) {
        let Some(a) = st.accounts.list.iter_mut().find(|a| a.agent == agent && a.id == id) else { return };
        let changed = a.models != models;
        a.models = models;
        st.accounts.learned.insert(id.into(), Learned { version, at: Utc::now() });
        self.save_accounts(st);
        if changed {
            self.broadcast(HubEvent::Accounts { accounts: st.accounts.list.clone() });
        }
    }
}
