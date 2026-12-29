//! Control messages.

use serde::{Deserialize, Serialize};

/// Which of the agent core's jobs an `AgentJob` push is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentJobKind {
    Restart,
    Handoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    Started,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    /// First message of every connection, from the side that connected.
    Hello {
        min: u16,
        max: u16,
        client: String,
    },
    Welcome {
        version: u16,
        server: String,
    },
    Refuse {
        reason: String,
        min: u16,
        max: u16,
    },
    /// Start receiving the session's output, at this size. `shown` is
    /// whether the view is on screen: a holder sizes the session to the
    /// smallest view shown (an older one ignores the field, and takes the
    /// size of the last attach or resize).
    Attach {
        cols: u16,
        rows: u16,
        #[serde(default = "yes")]
        shown: bool,
    },
    /// `shared`: the holder sizes the session to the smallest view shown,
    /// and sends every view the screen again when that size changes.
    Attached {
        cols: u16,
        rows: u16,
        #[serde(default)]
        shared: bool,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    /// The view went on or off screen. Only for a holder whose `Attached`
    /// said `shared` (an older one answers `Unsupported`).
    Visibility {
        shown: bool,
    },
    /// The screen and scrollback, as plain text or as VT sequences.
    Capture {
        vt: bool,
    },
    Captured {
        text: String,
    },
    /// For a holder: write the screen and scrollback (text and styles) to
    /// `path` for a replay after a reboot, unless it is unchanged.
    Checkpoint {
        path: String,
    },
    Checkpointed {
        written: bool,
    },
    Info,
    InfoReply(Box<SessionInfo>),
    Kill,
    Exited {
        status: i32,
    },
    List,
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Create(CreateSession),
    Created(Box<SessionInfo>),
    /// For the supervisor: pass `msg` (Info, Capture or Kill) to the named
    /// session's holder and return its answer.
    To {
        name: String,
        msg: Box<Msg>,
    },
    /// Where a session's holder listens, for a local client to attach to directly.
    Resolve {
        name: String,
    },
    Resolved {
        socket: String,
    },
    /// The workspace as the app's `zetty status` shows it: its
    /// `StatusSnapshot` keys, with which sessions are live, the program in
    /// front of each and its agent's state.
    GetStatus,
    Status {
        status: serde_json::Value,
    },
    /// Which of `panes` (full ids) run a program in front of their shell,
    /// read fresh from each holder; one that cannot be read counts as busy
    /// ("unknown"). For a hibernate (`hibernating`), an idle Claude with
    /// nothing of its own running is not: its conversation is handed off.
    Busy {
        panes: Vec<String>,
        #[serde(default)]
        hibernating: bool,
    },
    BusyPanes {
        /// `{pane (short id), command}` each, in the order asked.
        busy: Vec<serde_json::Value>,
    },
    /// A project for the folder at `path` (absolute, on the server's
    /// machine) with one tab there; `create` makes the folder, refusing one
    /// that exists, and `git` runs `git init` in it.
    OpenProject {
        path: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        create: bool,
        #[serde(default)]
        git: bool,
    },
    Opened {
        project: String,
        pane: String,
    },
    /// A clone of `project` called `name` (default: the next free fork-N),
    /// made on the server's machine.
    Clone {
        project: String,
        #[serde(default)]
        name: Option<String>,
    },
    Cloned {
        project: String,
        pane: String,
        path: String,
        /// The copy stands, but something about it did not work (its branch).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    /// The source's latest merged into the clone (conflicts left in it).
    UpdateClone {
        project: String,
    },
    /// The clone's work merged into its source (refused on a dirty source;
    /// a conflict is aborted and the source left as it was).
    MergeClone {
        project: String,
    },
    /// The clone's branch pushed to origin, for a pull request.
    PushClone {
        project: String,
    },
    /// Removes a clone and deletes its folder; with unsaved work only with
    /// `fetch` (its branch landed in the source first) or `discard`.
    RemoveClone {
        project: String,
        #[serde(default)]
        fetch: bool,
        #[serde(default)]
        discard: bool,
    },
    CloneDone {
        message: String,
    },
    /// Something only the app can do (show, focus, tiles, edit, reload, quit,
    /// Spaces, scratch panes, handoffs), for the app attached to this server.
    AppRequest {
        verb: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// The app's answer to an `AppRequest`: what the verb prints.
    AppDone {
        #[serde(default)]
        output: String,
        /// Set when the verb failed but printed its answer (`zetty move
        /// --json`, refused or uncertain): the error, for stderr.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<String>,
        /// The verb's exit status, with `failure`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<i32>,
    },
    /// Sent by this machine's Zetty app: this connection is the app, and
    /// the server pushes it each `AppRequest` as an `AppCall`. One at a
    /// time; never over the relay or from a peer. Answered `AppAttached`.
    AttachApp,
    AppAttached,
    /// An `AppRequest` for the app to carry out; `origin` is where it came
    /// from: `local`, `relayed` (over SSH) or `peer` (the tailnet).
    AppCall {
        id: u64,
        verb: String,
        #[serde(default)]
        args: serde_json::Value,
        origin: String,
    },
    /// A caller on Other Macs' port (47391) for the attached app: zettyd
    /// admitted it (`peer` is its WhoIs node, `address` its `ip:port`) and
    /// holds it until the app takes it with `TakeIncoming`. Not answered.
    AppIncoming {
        id: u64,
        address: String,
        #[serde(default)]
        peer: serde_json::Value,
    },
    /// Sent by this machine's app on a new local connection: hand caller
    /// `id` to this connection. Answered `Taken`, after which the
    /// connection carries the caller's raw bytes both ways.
    TakeIncoming {
        id: u64,
    },
    Taken,
    /// The app's answer to `AppCall` `id`: what the verb prints, or why it
    /// failed, and the app's `zetty` exit status for a failure (2 is a
    /// usage error, which the caller gets as `ErrorCode::Usage`). Not
    /// answered.
    AppReply {
        id: u64,
        #[serde(default)]
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<i32>,
    },
    /// The workspace the server owns (projects, tabs, panes), as JSON in
    /// `zetty-model`'s shape, so this crate stays free of the model.
    GetWorkspace,
    WorkspaceState {
        workspace: serde_json::Value,
    },
    /// One `zetty_model::Edit`. Answered with `Edited` once it is applied,
    /// its sessions started, and the workspace saved.
    Edit {
        edit: serde_json::Value,
    },
    Edited {
        seq: u64,
        /// The `zetty_model::Applied`: panes whose sessions started or ended.
        applied: serde_json::Value,
    },
    /// What a pane's agent reports (a hook firing): an `AgentReport` of
    /// zetty-model. Answered with `Reported`.
    AgentReport {
        report: serde_json::Value,
    },
    Reported,
    /// Every pane's agent status, as `{ "<pane id>": PaneAgent }`.
    GetAgents,
    Agents {
        agents: serde_json::Value,
    },
    /// Pushed to subscribers when what a pane's agent shows changes.
    AgentStatus {
        pane: String,
        agent: serde_json::Value,
    },
    /// Pushed to subscribers after the workspace and whenever a hibernation
    /// starts, ends or fails: every pane's handoff state, by full pane id
    /// (`writing`, `failed`, or `ready` for a hibernated pane with a
    /// waiting record). Sent only when it changed: none while no pane has
    /// a state.
    Handoffs {
        panes: std::collections::BTreeMap<String, String>,
    },
    /// The app has handed hibernation to this server (local only): from now
    /// on `ReplaceProject` keeps the server's own `hibernated` flag.
    /// Answered with `Edited`.
    OwnHibernation,
    /// Pushed to subscribers when a pane's agent asks for the person
    /// (`raised`) or ends a turn (`finished`): the app's notification and
    /// banner.
    AgentAttention {
        pane: String,
        raised: bool,
        finished: bool,
    },
    /// Turns this supervisor connection into one to the session's holder:
    /// after `Joined` every byte goes to the holder and back, starting with
    /// the client's `Hello` to it. For clients that cannot reach the
    /// holder's socket (over Tailscale or SSH).
    Join {
        name: String,
    },
    Joined,
    /// The Zettys on this server's tailnet, each `{name, address, node, os,
    /// online, admitted, refusal}` (`node`: the tailnet node's stable ID).
    Peers,
    PeerList {
        peers: Vec<serde_json::Value>,
    },
    /// Turns this connection into one to another server on the tailnet
    /// (`peer`: a name or address from `PeerList`); after `Dialed` the
    /// client says hello to that server. Only for this machine's own
    /// clients: a tailnet or relayed connection is refused (no hopping).
    Dial {
        peer: String,
        /// Reach the peer's Other Macs port (the app's protocol) instead of
        /// its server; the client then speaks that protocol.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        app: bool,
    },
    Dialed,
    /// What moving the project at `root` to `peer` would do (`zetty move
    /// --dry-run`), changing nothing on either Mac: `mode` (`full`, `git`,
    /// `sync`), the target `path`, `files` and `bytes` to send, the git
    /// `landing`, or the `refusal`. This machine's own clients only.
    /// Answered `MovePlanned`.
    MovePlan {
        root: String,
        peer: String,
    },
    MovePlanned {
        plan: serde_json::Value,
    },
    /// Moves the project at `root` to `peer`, carrying the app's
    /// `manifest` (layout and briefs) unread. Takes the connection: zero or
    /// more `MoveProgress`, then `MoveSent` or `Error`. This machine's own
    /// clients only.
    MoveSend {
        id: String,
        root: String,
        peer: String,
        #[serde(default)]
        manifest: serde_json::Value,
    },
    MoveProgress {
        sent: u64,
        total: u64,
        files: u64,
    },
    MoveSent {
        path: String,
        #[serde(default)]
        summary: serde_json::Value,
    },
    /// From another Mac's zettyd: the project at `rel_or_abs` (`~/…`, or
    /// an absolute path outside the home folder; also the key its records
    /// are kept under) is arriving, `mode` `git` or `files`.
    /// Takes the connection for the exchange in `moves/receive.rs`:
    /// `MoveProbe`, the manifest (`MoveEntries`) and need list
    /// (`MoveNeed`), each file (`MoveFile` then its bytes as `Input`
    /// frames) or the bundle (`MoveBundle`), then `MoveLand`, answered
    /// `MoveLanded` or `Error`. Tailnet peers only.
    MoveIn {
        id: String,
        rel_or_abs: String,
        mode: String,
        #[serde(default)]
        source: serde_json::Value,
        /// The source would send its bytes deflated, asked only over a
        /// relayed link. A target that agrees says so in its probe
        /// (`"deflate": true`); one that doesn't know the field ignores it
        /// and gets them as they are.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        deflate: bool,
    },
    /// The target's answer to `MoveIn`: `mode`, `path`, `free` bytes, and
    /// for git its `git` state.
    MoveProbe {
        plan: serde_json::Value,
    },
    /// Part of the source's manifest; `last` ends it.
    MoveEntries {
        entries: serde_json::Value,
        #[serde(default)]
        last: bool,
    },
    /// Part of the paths the target wants sent; `last` ends it.
    MoveNeed {
        paths: Vec<String>,
        #[serde(default)]
        last: bool,
    },
    /// One entry; a file's `size` bytes follow as `Input` frames.
    MoveFile {
        entry: serde_json::Value,
    },
    /// The git bundle; its `size` bytes follow as `Input` frames.
    MoveBundle {
        size: u64,
        info: serde_json::Value,
    },
    /// Everything is sent: land it.
    MoveLand {
        #[serde(default)]
        manifest: serde_json::Value,
        #[serde(default)]
        root_mode: Option<u32>,
        #[serde(default)]
        git: serde_json::Value,
    },
    MoveLanded {
        path: String,
        #[serde(default)]
        summary: serde_json::Value,
    },
    /// A move that landed here: where, and the app's manifest with each
    /// brief's path. This machine's own clients only.
    GetMove {
        id: String,
    },
    MoveInfo {
        path: String,
        #[serde(default)]
        manifest: serde_json::Value,
    },
    /// Sent by `zettyd relay` before its client's first byte: the
    /// connection comes over SSH.
    Relayed,
    /// This server's Tailscale node: how it stands (read only).
    GetTailnet,
    /// Signs the node in: starts it if it is not running, and answers with
    /// the page to open (`auth_url`), or how it stands if already in.
    TailnetLogin,
    /// Signs the node out; it keeps running, signed out, under its name.
    TailnetLogout,
    Tailnet {
        tailnet: TailnetInfo,
    },
    /// Names the machine's Zetty device (a `zetty-` name), now if the node
    /// runs and at every start after; this machine's own clients only.
    /// Answered `Tailnet`.
    RenameTailnet {
        name: String,
    },
    /// What this machine serves its tailnet peers: the server protocol
    /// (`server`, `zetty-server`) and Other Macs callers for the app
    /// (`app`, `zetty-serve`). Kept across restarts; turning one off ends
    /// what it served. This machine's own clients only. Answered `Serving`.
    SetServing {
        server: bool,
        app: bool,
    },
    Serving {
        server: bool,
        app: bool,
    },
    /// This machine's app hands its Tailscale sign-in (`state`, hex) to the
    /// server once, with the device's `name`: the server signs out the
    /// device it had, saves this one, answers `Adopted` and exits, for its
    /// service manager to start it on the adopted sign-in. One way only:
    /// nothing ever answers with a sign-in. This machine's own clients only.
    AdoptTailnet {
        state: String,
        name: String,
    },
    /// `restarting`: zettyd exits to start on the adopted sign-in (false
    /// when it was adopted already and nothing changed). `old_device_left`:
    /// the device it had could not be signed out (offline), so it stays in
    /// the tailnet, unusable, for its owner to remove.
    Adopted {
        #[serde(default)]
        restarting: bool,
        #[serde(default)]
        old_device_left: bool,
    },
    /// The node's whole view of the tailnet: `{backend, me, peers,
    /// login_name}`, each node `{stable_id, host_name, dns_name, os,
    /// user_id, tags, addresses, online}`; `null` with no node.
    GetTailnetStatus,
    TailnetStatus {
        status: serde_json::Value,
    },
    /// Quits the pane's agent and resumes its conversation in the same
    /// pane, keeping the session and its scrollback. Answered with
    /// `Restarted` as soon as it has started; how it ended is pushed to
    /// subscribers as `AgentJob`. Declined while the agent runs a turn,
    /// unless `force`; with `keep_input` (the default) a draft or a question
    /// in its box ends it before anything is sent.
    RestartAgent {
        pane: String,
        #[serde(default)]
        force: bool,
        #[serde(default = "yes")]
        keep_input: bool,
    },
    /// Hands the pane's work to a fresh agent session: its agent writes a
    /// brief to `~/.zetty/transfers/<pane>.md`, quits, and a new session
    /// starts on it under `to` (an account or harness; `None` is the same
    /// login). `asking`: the pane's own agent asked, nothing is typed into
    /// it and the prompt comes back (`HandoffAsked`). `brief_only`: the
    /// agent quits and no session starts (`zetty move`). `cancel` calls off
    /// one still waiting on its brief.
    Handoff {
        pane: String,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        asking: bool,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        cancel: bool,
        #[serde(default)]
        brief_only: bool,
    },
    HandoffAsked {
        prompt: String,
    },
    HandoffStarted,
    HandoffCancelled,
    /// Pushed to subscribers as a restart or handoff job starts relaunching
    /// a pane's agent and when it ends: `job` is `restart` or `handoff`,
    /// `phase` `started` or `finished`; a finished one carries the core's
    /// `finish` (`back`, `did_not_quit`, `kept_input`, …) and the message to
    /// show, if any.
    AgentJob {
        pane: String,
        job: AgentJobKind,
        phase: JobPhase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finish: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// Wakes a hibernated project; each pane with a handoff gets its agent
    /// back as `mode` says: `resume` it, start the harness `fresh`, or start
    /// nothing (`shell`, spending the handoffs). A pane without one wakes
    /// as a shell.
    Wake {
        project: String,
        mode: String,
    },
    /// Wakes a hibernated project as the one pane `pane`, started as
    /// `start` says: `handoff:<pane>` (a waiting handoff, by the pane it was
    /// filed under), `fresh:<harness>` or `shell`. Its other handoffs wait.
    /// Answered `Woke`.
    WakePane {
        project: String,
        pane: String,
        start: String,
    },
    /// Throws a waiting handoff away (the hibernated screen's bin).
    /// Answered `Edited`.
    DeleteHandoff {
        pane: String,
    },
    /// Every handoff record of `project` (a project id), waiting or on
    /// its way back: the app lists a Server Project's from here. Answered
    /// `HandoffList`.
    GetHandoffs {
        project: String,
    },
    /// Records in the agent core's wire shape (`HandoffRecord`).
    HandoffList {
        records: Vec<serde_json::Value>,
    },
    /// Starts a handoff left waiting on an awake project in a new pane (the
    /// new-pane chooser): the line to type there, planned on `account`'s
    /// login (the new pane's), and the record is spent. Answered
    /// `HandoffLine`.
    TakeHandoff {
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// `line`: nothing when the handoff starts as a shell. `resuming`: the
    /// agent's own conversation comes back.
    HandoffLine {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<String>,
        resuming: bool,
    },
    /// Retired: zettyd reads the user's config file itself. The previous
    /// release's apps send it; answered `Edited`, it changes nothing.
    SetSettings {
        values: std::collections::BTreeMap<String, String>,
    },
    /// Makes a throwaway terminal: a scratch project rooted at the user's
    /// home with one pane. With `owner` (a client's `Claim` token, the
    /// app's) the pane ends once that client is gone; without, once it has
    /// sat with no view attached at its prompt for a while. Answered
    /// `ScratchMade`.
    Scratch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner: Option<String>,
    },
    ScratchMade {
        project: String,
        pane: String,
    },
    /// Removes every scratch project; refused while one of their panes runs
    /// something unless `force`. Answered `Edited`.
    ScratchClear {
        #[serde(default)]
        force: bool,
    },
    /// Answered `Settings`.
    GetSettings,
    Settings {
        /// `hibernate-after`, `zetty-hibernate-handoffs` and
        /// `preserve-sessions`, as the config file writes them.
        values: std::collections::BTreeMap<String, String>,
        /// A Zetty app is attached.
        #[serde(default)]
        app: bool,
        /// The values come from the config file; false when there is none
        /// (every default), or from a zettyd older than this field.
        #[serde(default)]
        from_file: bool,
    },
    /// What an app shows (`on_screen`, its whole view: it replaces what this
    /// connection said before, and goes when the connection ends) and the
    /// projects somebody used since its last word (`used`): `hibernate-after`
    /// leaves both awake. From this machine's app, or another Mac's view of
    /// this server. Answered `Reported`.
    AppUse {
        #[serde(default)]
        on_screen: Vec<String>,
        #[serde(default)]
        used: Vec<String>,
    },
    /// Hibernates a project after each agent in it has compacted its
    /// conversation into a handoff (unless `handoff` is false). Answered at
    /// once with `Hibernating`; the project is put away when every agent is
    /// done, and left awake when one fails. `own` is the asking pane, which
    /// compacts itself: it is never typed into.
    Hibernate {
        project: String,
        #[serde(default = "yes")]
        handoff: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own: Option<String>,
    },
    /// How many agents are compacting; for `own`, `compact` (go ahead) or
    /// `none` (nothing to hand off).
    Hibernating {
        compacting: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        own: Option<String>,
    },
    /// Stops a hibernate still preparing: the project stays awake.
    /// Answered `HibernateCancelled`.
    CancelHibernate {
        project: String,
    },
    /// A project in the app's format (one of `workspace.json`'s projects),
    /// switched over to this server with its ids. `elsewhere` maps a pane
    /// (the app's surface id) to where it still lives, a zetty-model
    /// `Elsewhere`; `client` owns the panes of a project that does not
    /// preserve its sessions. Answered with `Edited`.
    ImportProject {
        project: serde_json::Value,
        #[serde(default)]
        elsewhere: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
    /// A switched project's layout again, in the app's format with the same
    /// `elsewhere` marks as `ImportProject`: replaces the server's copy, no
    /// session started or ended. Answered with `Edited`.
    ReplaceProject {
        project: serde_json::Value,
        #[serde(default)]
        elsewhere: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
    },
    /// A project (by id) in the app's format; `release` also takes it out
    /// of this server's workspace, its sessions going on. Answered with
    /// `Exported`.
    ExportProject {
        project: String,
        #[serde(default)]
        release: bool,
    },
    Exported {
        project: serde_json::Value,
    },
    HibernateCancelled,
    /// How many panes are having their agent typed back in.
    Woke {
        agents: usize,
    },
    Restarted,
    /// This server's agent accounts (`Account`s of zetty-model).
    GetAccounts,
    Accounts {
        accounts: serde_json::Value,
    },
    AddAccount {
        harness: String,
        name: String,
        config_dir: String,
    },
    /// Refused while any pane uses the account.
    RemoveAccount {
        id: String,
    },
    /// Says which client this connection is, after the hello. Panes owned by
    /// that client end once no connection has claimed it for a grace period;
    /// a reconnect with the same token is the same client.
    Claim {
        token: String,
    },
    Claimed,
    /// Which build this server is (`VERSION`, with its commit): the app
    /// restarts a server left running from before it was updated.
    GetVersion,
    Version {
        server: String,
    },
    /// The macOS grants of the holder identity (Full Disk Access,
    /// Accessibility, Screen Recording), read by a holder the server starts
    /// for it. Answered with `Permissions`.
    GetPermissions,
    /// Asks for one grant (`full_disk`, `accessibility`,
    /// `screen_recording`) as the holder identity, which may show macOS's
    /// prompt. Answered with `Permissions`, read after asking.
    RequestPermission {
        kind: String,
    },
    /// `{"supported": bool, "grants": [{"kind", "status"}…]}`, a status
    /// being `granted`, `missing` or `unknown`.
    Permissions {
        report: serde_json::Value,
    },
    /// Answered with the current `WorkspaceChanged`; from then on every
    /// change is pushed to this connection, in `seq` order.
    Subscribe,
    WorkspaceChanged {
        seq: u64,
        workspace: serde_json::Value,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    /// A message from a newer peer that this build does not know; answered
    /// with `Unsupported` rather than ending the connection.
    #[serde(other)]
    Unknown,
}

/// How a server's Tailscale node stands.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TailnetInfo {
    /// `Off` (no node), or Tailscale's own: `NeedsLogin`, `Starting`,
    /// `Running`, `Stopped`, …
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<String>,
    /// The node's device name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its first tailnet address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TailnetInfo {
    pub const OFF: &'static str = "Off";
    pub const RUNNING: &'static str = "Running";
    pub const NEEDS_LOGIN: &'static str = "NeedsLogin";
    /// Signed in, waiting for the tailnet's admin to approve the device.
    pub const NEEDS_MACHINE_AUTH: &'static str = "NeedsMachineAuth";
    /// No node: its saved sign-in waits on a locked login Keychain, and it
    /// starts once that is unlocked.
    pub const KEYCHAIN_LOCKED: &'static str = "KeychainLocked";

    pub fn off() -> TailnetInfo {
        TailnetInfo {
            state: TailnetInfo::OFF.into(),
            ..TailnetInfo::default()
        }
    }

    /// One line for people.
    pub fn describe(&self) -> String {
        let mut line = match self.state.as_str() {
            TailnetInfo::OFF => "signed out of Tailscale".to_owned(),
            TailnetInfo::NEEDS_LOGIN => match &self.auth_url {
                Some(url) => format!("signed out of Tailscale; sign in at {url}"),
                None => "signed out of Tailscale".to_owned(),
            },
            TailnetInfo::NEEDS_MACHINE_AUTH => {
                "waiting for your tailnet's admin to approve this device".to_owned()
            }
            TailnetInfo::KEYCHAIN_LOCKED => {
                "waiting for the login Keychain to be unlocked, then it starts".to_owned()
            }
            TailnetInfo::RUNNING => {
                let name = self.name.as_deref().unwrap_or("this node");
                match &self.address {
                    Some(a) => format!("on Tailscale as {name} ({a})"),
                    None => format!("on Tailscale as {name}"),
                }
            }
            other => format!("Tailscale is {}", other.to_lowercase()),
        };
        if let Some(e) = &self.error {
            line.push_str(&format!(" ({e})"));
        }
        line
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub name: String,
    pub holder_pid: i32,
    pub child_pid: i32,
    pub foreground_pgid: Option<i32>,
    /// The name of the program in front of the terminal, when it is not the
    /// session's own program (an idle shell has none). Live in `Info` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub cwd: String,
    pub command: Vec<String>,
    pub created_unix: i64,
    pub holder_protocol: u16,
    /// When a person last typed into the session (Unix milliseconds): input
    /// from an attached view, never a one-shot send. Live in `Info` only;
    /// an older holder leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_input_unix_ms: Option<i64>,
    /// How many views are attached now. Live in `Info` only; an older
    /// holder leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_views: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSession {
    pub name: Option<String>,
    pub cwd: String,
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotFound,
    BadName,
    Exists,
    Unsupported,
    Internal,
    /// A tailnet peer that may not connect, told why before it is closed.
    Refused,
    /// The request's arguments were wrong: a window verb the app's `zetty`
    /// refused with its usage (exit 2). The CLI exits 2, as for its own.
    Usage,
    /// A code from a newer peer.
    #[serde(other)]
    Other,
}

fn yes() -> bool {
    true
}
