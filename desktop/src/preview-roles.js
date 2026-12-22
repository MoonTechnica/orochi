// The standalone preview has no Rust host; supply editable sample roles.
{
  const invoke = window.__TAURI__.core.invoke;
  const builtins = [
    { name: "researcher", instruction: "Investigate and report the evidence.", writes: false, lead: false },
    { name: "engineer", instruction: "Implement and verify the work.", writes: true, lead: false },
    { name: "reviewer", instruction: "Review the work and report problems.", writes: false, lead: false },
  ].map((role) => ({ ...role, may_hire: [], max_reports: null }));
  let roles = [];
  let team = {};
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "org_roles") {
      return { builtins: builtins.map((role) => role.name), roles: [
        ...builtins.map((role) => roles.find((r) => r.name === role.name) || role),
        ...roles.filter((role) => !builtins.some((r) => r.name === role.name)),
      ] };
    }
    if (name === "settings") {
      const config = await invoke(name, args);
      return { ...config, org: { ...(config?.org || {}), ...team, roles } };
    }
    if (name === "save_settings") { roles = args.settings.org.roles; return null; }
    if (name === "save_org_role") {
      roles = [...roles.filter((role) => role.name !== args.role.name), args.role];
      return null;
    }
    if (name === "remove_org_role") {
      roles = roles.filter((role) => role.name !== args.expected.name);
      return null;
    }
    if (name === "save_org_team") {
      team = { enabled: args.enabled, max_depth: args.maxDepth, max_members: args.maxMembers, max_reports: args.maxReports };
      return null;
    }
    return invoke(name, args);
  };
}
