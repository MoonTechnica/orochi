// The standalone HTML preview has no host. Edits stay on this page and no
// local program can be started from it.
(() => {
  const base = window.__TAURI__.core.invoke;
  let profiles = [{
    name: "Code review", disabled: false, agents: [], models: [], tasks: ["review"], languages: [],
    complexities: [], read_only: null, prefer: false, effort: "complex", reasoning: null,
    skills: ["review*"], mcp: [], require_mcp: [],
    system_prompt: "Report defects in order of severity. Include a file and line for each one.",
    hooks: [],
  }];
  window.__TAURI__.core.invoke = async (name, args = {}) => {
    if (name === "execution_profiles") return structuredClone(profiles);
    if (name === "save_execution_profiles") {
      profiles = structuredClone(args.profiles);
      return;
    }
    if (name === "pending_logins") return [];
    if (name === "preview_profile" || name === "setup_login" || name === "login_from_message") {
      let language = window.navigator.language;
      try {
        const saved = JSON.parse(localStorage.getItem("lang"));
        if (typeof saved === "string" && saved) language = saved;
      } catch { /* Storage can be unavailable in a standalone preview. */ }
      if (name !== "preview_profile") {
        return Promise.reject(language.startsWith("ja")
          ? "サインインには Orochi デスクトップアプリをお使いください。"
          : "Open the Orochi desktop app to sign in.");
      }
      return Promise.reject(language.startsWith("ja")
        ? "このページでは編集画面を試せます。実行先の確認には Orochi デスクトップアプリをお使いください。"
        : "Open the Orochi desktop app to evaluate a route. This page only previews the editor.");
    }
    return base(name, args);
  };
})();
