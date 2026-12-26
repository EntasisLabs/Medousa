# Packages (Settings)

**Audience:** Medousa app users who want optional binaries without opening the
standalone installer.

Home already ships with the **engine** (daemon, CLI, and TUI). Packages is where
you add more later — coding support, the shell session host, governed computer
control, offline brain, messaging adapters, or the MCP gateway. Those
optional binaries are separate programs; they are not compiled into
`medousa_daemon`.

From a terminal you can also use:

```bash
medousa packages status
medousa pull mcp-gateway
medousa pull telegram
medousa update
```

---

## Open Packages

1. Open **Settings** (gear).
2. Choose **Packages** in the left nav (desktop), or find **Packages** under
   Connection → Extras on some layouts.

You should see a short list of optional components with **Install**, **Update**,
or **Installed**.

---

## What you can install

| Package | What you get |
|---------|----------------|
| **Offline brain** | `medousa_local` — on-device inference for Gemma |
| **MCP gateway** | Connect MCP tool servers to Medousa |
| **Coding engine** | Project language-service bridge used by Code |
| **Language servers** | Pyright plus TypeScript and Svelte language support |
| **Shell session host** | Shared workshop PTYs for Terminal and interactive project tasks |
| **Computer control** | `medousa-computer` — governed native desktop observation and actions (macOS platform proof) |
| **Telegram / Discord / Slack / WhatsApp** | Channel adapter binaries |

**Not listed here (on purpose):**

- The **desktop app** — you’re already in it
- The **engine** — bundled with Home
- **Model weights** — download from the private-brain / Models UI after Offline
  brain is installed
- **Iroh** and **OpenTelemetry** — compile-time engine features
  (`iroh-transport`, `otel-export`), not Settings → Packages binaries

---

## Install or update

1. Click **Install** (or **Update** when a newer build is available).
2. Wait for the progress line — one install at a time is enough.
3. When it says **Installed**, the binary is under your Medousa data directory
   (`…/medousa/bin`). Home finds it automatically.

For **Computer control**, restart that workshop's daemon after installing, then
open **Settings → Runtime Controls → Computer**. Medousa reports Accessibility,
focused-window pixels, and foreground-input readiness independently. This
check is safe to refresh: it reports the workshop computer's current operating
system permissions without opening a permission prompt. Use **Computer
workshop** to choose among paired workshops that advertise authorized computer
control. The status and guidance belong to that selected computer—not to the
phone or desktop running the Medousa window. Choose **Watch** for a bounded live
view of its focused window. That view is pinned to the selected runtime and
desktop session even if you change the default while it is open. **Take
control** immediately fences queued Medousa actions; use the target computer
directly, then choose **Return to Medousa** when it may resume. Closing the view
does not silently change who has control. An unavailable or revoked exact
workshop fails closed rather than redirecting the view.

Need model weights next? Use the link to **Connection → Extras** (private brain
panel) or **Settings → Models**, then download Gemma.

Downloading prepares the model but does not load it into memory. Medousa starts
the local inference worker when the first chat turn targets **Medousa Local**.
To release the model memory immediately, open **Settings → Connection → Private
brain** and choose the power button. The next local turn loads it again.

## Manage MCP tools

After installing the MCP gateway, open **Settings → MCP** and connect a server.
In the native app, open **Tools → Server permissions** on that server. Choose a
level and select **Save & restart**. The gateway restarts for all servers, but
only the selected server’s permission changes. To revoke access, choose a more
restrictive level and save again.

| Permission | What happens in chat |
|---|---|
| Default | The workshop decides when to ask. Existing configurations keep their rules. |
| Read only | Only tools classified as reads are available. |
| Ask before changes | Medousa asks before using a tool that can change external data. |
| Full access | Enabled tools can run without separate MCP approval, including tools that can spend money or delete resources. |

Full access applies to all chats using this gateway and includes newly discovered
tools unless disabled. Disabled tools and explicit policy denials still apply.
Scheduled jobs keep their own restrictions. The provider still controls access
to your account. A server can route many operations through one tool. For
example, DigitalOcean’s `invoke_tool` can both list and delete Droplets, so
**Read only** blocks it even for a list request.

Open **Tools** to disable individual tools or add discovery hints.
Hints are comma-separated capability ids or natural search words; for example,
`web_research`, `web`, and `internet` let Medousa find a web-search tool even
when the server's own description uses different language.

Before allocating model memory, Medousa verifies that the installed model index
contains file-level SHA-256 evidence and fingerprints the worker binary. It then
waits for a versioned handshake identifying the exact worker generation, PID,
model, artifact, and resource recipe. A different program—or an old worker with
an incompatible protocol—on the local inference port is never treated as a
ready Local Brain. If verification evidence is missing, remove and reinstall
the model package rather than loading it from the network at request time.

Before loading, Medousa keeps at least 4 GiB or 25% of system memory—whichever
is larger—available for the OS and other apps. When accelerator memory counters
are available, it also reserves at least 512 MiB or 10% of that device's
capacity and requires the model to fit both envelopes. If the chosen model
cannot fit, it stays cold and Medousa explains which envelope refused it instead
of trying the allocation. Missing device counters are reported explicitly and
fall back to host-only admission. Automatic recommendations prefer the
strongest smaller model that fits right now. An idle local worker exits after
five minutes. During model loading, Medousa also holds a short-lived per-user
activation reservation. This prevents two workers or workshops from both
claiming the same not-yet-allocated headroom at once; crashed-process
reservations are reclaimed automatically.

### Benchmark an installed local model

Developers can capture a content-free lifecycle manifest for the current engine:

```bash
cargo run --manifest-path crates/medousa-local-inference/Cargo.toml \
  --features embedded-inference-metal \
  --bin medousa_local_bench -- \
  --model-id gemma-4-e2b-it-qat \
  --output local-benchmark.json
```

Use `embedded-inference-cuda` on qualified NVIDIA builds or
`embedded-inference` for the CPU baseline. The command never downloads a model
and refuses an uninstalled or unsafe one. It uses a deterministic synthetic
prompt and records only build/recipe identity, phase timings, response byte
counts, and host/process memory—including reclaimed RSS at 1, 5, and 10 seconds.
Metal builds also record current process allocation and Apple's recommended
working set. NVIDIA systems load the driver-provided NVML library directly for
device identity, driver version, physical and current-process VRAM,
utilization, power, temperature, clocks, and throttle reasons; this does not
require the CUDA toolkit. `nvidia-smi` runs only as a compatibility fallback
when the native collector is absent or unhealthy. AMD systems normalize the
same physical and current-process memory, utilization, power, temperature, and
clock evidence through the native AMD SMI library on Linux. AMD SMI's ABI major
is checked before versioned structures are used; incompatible or unhealthy
libraries fall back to `amd-smi` JSON.
On Windows, Medousa also queries DXGI/WDDM directly for each hardware adapter's
current process budget and usage. When a Vulkan loader and
`VK_EXT_memory_budget` are available, it reads device-local heap size, budget,
and this process's estimated Vulkan usage without creating a logical device.
Vulkan evidence is scoped to the Vulkan backend; it is never used as a proxy
for CUDA or HIP allocations.
Unsupported counters remain `null` and are
named in `unavailableFields`; they are never reported as a measured zero. The
shared contract also distinguishes physical memory from a dynamic per-process
budget. Metal working-set, Windows WDDM, and Vulkan budget sources subtract the
current process usage from that budget before admission; physical free VRAM is
not substituted when a stricter budget exists. Dynamic OS/API budgets take
precedence over vendor physical-memory counters, which take precedence over
command-line fallbacks for the same device. A reported dynamic
budget without trustworthy process usage fails closed and remains `null` in the
evidence instead of becoming a fabricated zero. The
manifest never stores the prompt or generated content. A successful, complete
run also updates a local peak-calibration record keyed by model, runtime,
quantization, context/batch recipe, CPU architecture, accelerator backend, and
device identity. Admission uses the recorded high-water mark with 15% plus 256
MiB of slack, but never lowers the catalog's static estimate. Failed or
incomplete benchmarks do not change admission.

For repeated context/batch cells and lifecycle soak, preview the matrix first;
model loading only begins when `--execute` is present:

```bash
scripts/benchmark-local-inference-matrix.sh \
  --model-id gemma-4-e2b-it-qat \
  --contexts 1024,2048,4096 \
  --iterations 100 \
  --output-dir local-benchmarks

# Repeat with the same arguments plus --execute after reviewing the run count.
```

Generate the fail-closed release report after the matrix finishes:

```bash
scripts/analyze-local-inference-benchmarks.py local-benchmarks \
  --output local-inference-report.md
```

The report groups exact artifact, executable, recipe, context, and batch
identities. It checks completed cycles, peak-prediction error, swap growth,
10-second RSS reclamation, 100-cycle coverage, and settled-RSS trend. Missing
evidence stays unknown or failed rather than being treated as a pass.

---

## Remove

Optional packages show **Remove**. That deletes the binary and package marker
from your data directory. Your chats and vault stay put.

---

## Advanced: Medousa Installer

At the bottom of Packages, **Open Medousa Installer…** launches the standalone
installer in modify mode when it’s installed. Use that for repair, full
workloads (Express / Offline workstation / Developer), or headless-oriented
layouts.

Most people never need it after Home-first install.

Operators / CI: [Install & self-host](../cookbook/install-and-self-host.md) ·
[Release to R2](../cookbook/release-to-r2.md).

---

## Tips

- Packages needs a network path to your **release manifest**
  (`MEDOUSA_RELEASE_BASE_URL` or the embedded release defaults).
- Mobile apps run embedded Personal but don’t install desktop binaries — do
  Packages on the Mac or PC that hosts those workloads.
- After installing a channel adapter, configure tokens under messaging /
  [Channels](channels.md).

### GitHub reviews

The **GitHub reviews** package adds repository-hosted reviews through the connected workshop. It uses an existing native GitHub or CLI sign-in. See [Reviews](reviews.md#repository-hosted-reviews) for setup and the first read-only workflow.
