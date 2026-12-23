import { test } from "node:test";
import assert from "node:assert/strict";
import { handleTabsMessage, sameProject } from "./tui.ts";

test("sameProject: exact match", () => {
  assert.ok(sameProject("/path/to/project", "/path/to/project"));
});

test("sameProject: child directory", () => {
  assert.ok(sameProject("/path/to/project", "/path/to/project/subdir"));
});

test("sameProject: parent directory", () => {
  assert.ok(sameProject("/path/to", "/path/to/project"));
});

test("sameProject: different paths", () => {
  assert.ok(!sameProject("/path/to/project", "/other/path"));
});

test("handleTabsMessage: missing action defaults to open", () => {
  const msg = {
    sessionID: "ses_123",
    agent: "mentor",
    directory: "/path/to/project",
  };
  const context = {
    ui: {
      tabs: {
        open: (sid: string) => {
          assert.equal(sid, "ses_123");
        },
        enabled: () => true,
      },
      toast: {
        show: (opts: any) => {
          assert.ok(opts.message.includes("opened"));
          assert.ok(opts.message.includes("mentor"));
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(handleTabsMessage(msg, context));
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: explicit open action", () => {
  const msg = {
    action: "open",
    sessionID: "ses_456",
    agent: "build",
    directory: "/path/to/project",
  };
  const context = {
    ui: {
      tabs: {
        open: (sid: string) => {
          assert.equal(sid, "ses_456");
        },
        enabled: () => true,
      },
      toast: {
        show: (opts: any) => {
          assert.ok(opts.message.includes("opened"));
          assert.ok(opts.message.includes("build"));
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(handleTabsMessage(msg, context));
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: close action with tabs enabled", () => {
  const msg = {
    action: "close",
    sessionID: "ses_789",
    agent: "orchestrator",
    directory: "/path/to/project",
  };
  let closeCalled = false;
  const context = {
    ui: {
      tabs: {
        close: (sid: string) => {
          closeCalled = true;
          assert.equal(sid, "ses_789");
        },
        enabled: () => true,
      },
      toast: {
        show: (opts: any) => {
          assert.ok(opts.message.includes("closed"));
          assert.ok(opts.message.includes("orchestrator"));
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(handleTabsMessage(msg, context));
    assert.ok(closeCalled, "close should have been called");
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: close action with tabs disabled returns false", () => {
  const msg = {
    action: "close",
    sessionID: "ses_999",
    agent: "mentor",
    directory: "/path/to/project",
  };
  const context = {
    ui: {
      tabs: {
        close: () => {
          throw new Error("close should not be called when tabs disabled");
        },
        enabled: () => false,
      },
      toast: {
        show: () => {},
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(!handleTabsMessage(msg, context));
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: unknown action returns false", () => {
  const msg = {
    action: "unknown",
    sessionID: "ses_000",
    agent: "mentor",
    directory: "/path/to/project",
  };
  const context = {
    ui: {
      tabs: {
        open: () => {
          throw new Error("open should not be called for unknown action");
        },
        close: () => {
          throw new Error("close should not be called for unknown action");
        },
        enabled: () => true,
      },
      toast: {
        show: () => {
          throw new Error("toast should not be shown for unknown action");
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(!handleTabsMessage(msg, context));
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: missing sessionID returns false", () => {
  const msg = {
    action: "open",
    agent: "mentor",
    directory: "/path/to/project",
  };
  const context = {
    ui: {
      tabs: {
        open: () => {
          throw new Error("open should not be called");
        },
        enabled: () => true,
      },
      toast: {
        show: () => {
          throw new Error("toast should not be shown");
        },
      },
    },
  };

  assert.ok(!handleTabsMessage(msg, context));
});

test("handleTabsMessage: missing directory returns false", () => {
  const msg = {
    action: "open",
    sessionID: "ses_123",
    agent: "mentor",
  };
  const context = {
    ui: {
      tabs: {
        open: () => {
          throw new Error("open should not be called");
        },
        enabled: () => true,
      },
      toast: {
        show: () => {
          throw new Error("toast should not be shown");
        },
      },
    },
  };

  assert.ok(!handleTabsMessage(msg, context));
});

test("handleTabsMessage: mismatched project returns false", () => {
  const msg = {
    action: "open",
    sessionID: "ses_123",
    agent: "mentor",
    directory: "/other/path",
  };
  const context = {
    ui: {
      tabs: {
        open: () => {
          throw new Error("open should not be called");
        },
        enabled: () => true,
      },
      toast: {
        show: () => {
          throw new Error("toast should not be shown");
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(!handleTabsMessage(msg, context));
  } finally {
    process.cwd = originalCwd;
  }
});

test("handleTabsMessage: default agent name in toast", () => {
  const msg = {
    action: "open",
    sessionID: "ses_123",
    directory: "/path/to/project",
  };
  let toastMessage = "";
  const context = {
    ui: {
      tabs: {
        open: () => {},
        enabled: () => true,
      },
      toast: {
        show: (opts: any) => {
          toastMessage = opts.message;
        },
      },
    },
  };

  const originalCwd = process.cwd;
  process.cwd = (() => "/path/to/project") as any;
  try {
    assert.ok(handleTabsMessage(msg, context));
    assert.ok(
      toastMessage.includes("agent"),
      "Should use 'agent' when agent not provided"
    );
  } finally {
    process.cwd = originalCwd;
  }
});
