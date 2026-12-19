// Browser-only stand-in for the Rust backend, used when the page is opened
// outside the app (design checks). `?demo=` picks a state:
// normal | empty | error | offline | busy | messages. Sample data only.

const raw = (repo, path) => `https://raw.githubusercontent.com/H4ck3rPr0G4m3r/${repo}/main/${path}`;
const gh = (repo) => `https://github.com/H4ck3rPr0G4m3r/${repo}`;

const sample = () => [
  {
    repo: "BettrFTHR", name: "BettrFTHR", isSelf: false,
    description: "Small, reliable, local-first game clipper for Windows (Rust engine + Tauri UI)",
    iconUrl: raw("BettrFTHR", "app/src-tauri/icons/128x128.png"),
    latest: "1.4.1", installed: "1.4.0", status: "update",
    notes: "## Performance\n- Faster clip export\n- Lower idle CPU use\n- Fixed a crash when the capture device changes",
    publishedAt: "2026-12-12T11:43:06Z", assetSize: 9_400_000,
  },
  {
    repo: "Boarder", name: "Boarder", isSelf: false,
    description: "Free, light soundboard for Windows: your mic and your sounds into one virtual cable",
    iconUrl: raw("Boarder", "app/src-tauri/icons/128x128.png"),
    latest: "0.1.3", installed: "0.1.2", status: "update",
    notes: "### Even more push to talk updates\n- Push to talk works while games are focused\n- New release key option",
    publishedAt: "2026-11-30T13:22:31Z", assetSize: 6_100_000,
  },
  {
    repo: "MacroForge", name: "MacroForge", isSelf: false,
    description: "A lightweight macro app written in Rust for Windows.",
    iconUrl: raw("MacroForge", "src-tauri/icons/128x128.png"),
    latest: "1.0.1", installed: "1.0.1", status: "current",
    notes: "Initial release", publishedAt: "2026-10-04T10:34:18Z", assetSize: 4_800_000,
  },
  {
    repo: "Motwi", name: "Motwi", isSelf: false,
    description: "AI-assisted Twitch chat moderation tool",
    iconUrl: null, latest: "0.1.0", installed: null, status: "available",
    notes: "First public build", publishedAt: "2026-10-31T09:36:15Z", assetSize: 21_992_624,
  },
  {
    repo: "Resona", name: "Resona", isSelf: false,
    description: "Real-time GPU voice changer for RVC models, low latency, low artifacts",
    iconUrl: raw("Resona", "app/src-tauri/icons/128x128.png"),
    latest: "0.1.0", installed: null, status: "available",
    notes: "", publishedAt: "2026-12-18T10:00:00Z", assetSize: 14_200_000,
  },
  {
    repo: "puhdater", name: "Puhdater", isSelf: true,
    description: "One-click installer and updater for H4ck3rPr0G4m3r's Windows apps",
    iconUrl: null, latest: "0.1.0", installed: "0.1.0", status: "current",
    notes: "", publishedAt: "2026-12-19T10:00:00Z", assetSize: 4_200_000,
  },
].map((a) => ({ ...a, repoUrl: gh(a.repo), releaseUrl: `${gh(a.repo)}/releases/latest`, assetName: `${a.repo}-setup.exe` }));

export function mockBackend(mode) {
  const listeners = [];
  const emit = (payload) => listeners.forEach((fn) => fn({ payload }));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let apps = sample();

  const snap = (over = {}) => ({ apps, checkedAt: Date.now() - 3 * 3600e3, problem: null, error: null, ...over });

  return {
    listen: async (ev, fn) => listeners.push(fn),
    async invoke(cmd, args) {
      switch (cmd) {
        case "cached":
          return ["normal", "busy", "messages", "offline", "refreshfail"].includes(mode) ? snap() : { apps: [], error: "not cached" };
        case "refresh":
          await sleep(mode === "loading" ? 1e9 : mode === "normal" ? 600 : 0);
          if (mode === "empty") { apps = []; return snap(); }
          if (mode === "error") return { apps: [], checkedAt: null, problem: "offline", error: "Can't reach GitHub" };
          if (mode === "offline") return snap({ problem: "offline" });
          if (mode === "refreshfail") return { apps: [], checkedAt: Date.now() - 3600e3, problem: "rateLimited", error: "GitHub rate limit reached" };
          return snap({ checkedAt: Date.now() });
        case "install": {
          const a = apps.find((x) => x.repo === args.repo);
          if (mode === "messages" && !args.closeFirst) return { result: "running", app: a };
          for (let r = 0; r <= a.assetSize; r += a.assetSize / 25) {
            emit({ repo: a.repo, stage: "downloading", received: r, total: a.assetSize });
            await sleep(60);
          }
          emit({ repo: a.repo, stage: "verifying", received: a.assetSize, total: a.assetSize });
          await sleep(300);
          emit({ repo: a.repo, stage: "installing", received: 0, total: 0 });
          await sleep(900);
          a.installed = a.latest;
          a.status = "current";
          return { result: "done", app: a };
        }
        default:
          return null;
      }
    },
  };
}
