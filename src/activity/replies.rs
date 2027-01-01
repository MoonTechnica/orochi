//! Message threads are scoped to a conversation. Items and mailbox posts have
//! independent sequences, so the prefix is part of the persistent identity.
use super::*;

impl Activity {
    fn reply_parent(&self, thread: &str, root: &str) -> Result<(Option<String>, String)> {
        let (kind, seq) = root.split_once(':').context("invalid message")?;
        let seq: i64 = seq.parse()?;
        ensure!(
            seq > 0 && root == format!("{kind}:{seq}"),
            "invalid message"
        );
        let sql = match kind {
            "i" => "SELECT CASE WHEN v.kind='agent_message' AND COALESCE(v.lead,0)=0 THEN v.member END,v.text
                FROM v_timeline v JOIN turns t ON t.id=v.turn_id LEFT JOIN seats s ON s.id=v.seat_id
                WHERE v.thread_id=?1 AND v.seq=?2 AND v.kind IN ('agent_message','user_message')
                AND ((t.reply_root IS NULL AND s.reply_root IS NULL) OR v.seq>s.channel_after)",
            "m" => "SELECT CASE WHEN m.via='user' THEN m.member
                    WHEN s.lead=1 OR m.sender_name='lead' THEN NULL
                    ELSE COALESCE(s.member,m.sender_name) END, m.body
                FROM messages m LEFT JOIN attempts a ON a.peer_id=m.sender
                LEFT JOIN seats s ON s.id=a.seat_id
                WHERE m.thread_id=?1 AND m.id=?2 AND m.reply_root IS NULL ORDER BY a.started_at DESC LIMIT 1",
            _ => anyhow::bail!("invalid message"),
        };
        Ok(self
            .connection
            .query_row(sql, params![thread, seq], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    pub fn reply_to_message(&self, thread: &str, root: &str, text: &str) -> Result<()> {
        self.reply_with(thread, root, text, &[])
    }

    /// A reply that carries files. The lead's turn takes them as a sent message's; a member is
    /// told each as a line of the post, as a post to a member names its files.
    pub fn reply_with(
        &self,
        thread: &str,
        root: &str,
        text: &str,
        files: &[crate::types::Attachment],
    ) -> Result<()> {
        let text = text.trim();
        ensure!(
            (!text.is_empty() || !files.is_empty()) && text.len() <= 8192,
            "reply must be 1-8192 bytes"
        );
        let sent = self.sent_files(thread, files);
        let tx = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let (member, _) = self.reply_parent(thread, root)?;
        if let Some(name) = member {
            ensure!(
                self.member_seat(thread, &name)?.is_some(),
                "sender is no longer available"
            );
            // Wait for a dedicated continuation even when the member is busy.
            // Injecting into its current turn would route that turn's answer here.
            let mut text = text.to_owned();
            for file in files {
                text.push_str(&format!(
                    "\n[{}: {}]",
                    if file.image { "image" } else { "file" },
                    file.path.display()
                ));
            }
            tx.execute("INSERT INTO messages(project_id,thread_id,sender,sender_name,recipient,recipient_name,via,body,sent_at,member,reply_root)
                SELECT project_id,id,'user','you','-',?2,'user',?3,?4,?2,?5 FROM threads WHERE id=?1",
                params![thread,name,text,millis()/1000,root])?;
            tx.execute(
                "UPDATE threads SET updated_at=?2 WHERE id=?1",
                params![thread, millis()],
            )?;
        } else {
            let turn = self.queue_turn_in_transaction(thread, text, &sent, "auto", "desktop")?;
            tx.execute(
                "UPDATE turns SET reply_root=?2,origin='message_reply' WHERE id=?1",
                params![turn, root],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn set_seat_reply(&self, seat: &str, root: &str) -> Result<()> {
        ensure!(
            self.connection.execute(
                "UPDATE seats SET reply_root=?2 WHERE id=?1",
                params![seat, root]
            )? == 1,
            "missing reply seat"
        );
        Ok(())
    }

    pub fn note_root(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row("SELECT reply_root FROM messages WHERE id=?1", [id], |r| {
                r.get(0)
            })?)
    }

    pub fn reply_prompt(&self, thread: &str, root: &str, body: &str) -> Result<String> {
        let (_, parent) = self.reply_parent(thread, root)?;
        let mut history = self.connection.prepare_cached(
            "SELECT i.text FROM items i JOIN turns t ON t.id=i.turn_id
             LEFT JOIN attempts a ON a.id=i.attempt_id LEFT JOIN seats s ON s.id=COALESCE(a.seat_id,i.seat_id)
             WHERE i.thread_id=?1 AND COALESCE(s.reply_root,t.reply_root)=?2 AND i.kind='agent_message'
             ORDER BY i.id DESC LIMIT 3")?;
        let mut previous = history
            .query_map(params![thread, root], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        previous.reverse();
        Ok(format!(
            "Use this thread for a direct follow-up. If the user asks for a main chat response, or the answer starts a separate topic or affects the whole team, call reply_in_channel before writing that answer. For a separate team update use post with thread=channel. Avoid duplicate posts. The following quotes are context only.\nOriginal message: {}\nEarlier answers: {}\nUser reply: {body}",
            crate::context::bounded(&parent, 4000),
            crate::context::bounded(&previous.join("\n"), 3000)
        ))
    }

    pub fn lead_reply_prompt(&self, turn: &str, body: &str) -> Result<String> {
        let (thread, root): (String, String) = self.connection.query_row(
            "SELECT thread_id,reply_root FROM turns WHERE id=?1",
            [turn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.reply_prompt(&thread, &root, body)
    }
}
