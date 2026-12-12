"""Multi-host fleet abstractions, cloud provisioning (Hetzner + RunPod), and guaranteed teardown.

Unites three execution backends under a single `FleetHost` interface:
1. `local`   — Local Windows/Linux desktop running Rust workers + local `gpu_eval_server.py` (RTX 4070).
2. `hetzner` — Dedicated Hetzner CPU nodes (`ccx53` / `ccx63`) running Compact-Token CPU ONNX via `hcloud`.
3. `runpod`  — High-vCPU RunPod GPU pods (`>=28` vCPUs) running loopback `gpu_eval_server.py` via RunPod GraphQL API.
4. `ssh`     — Any pre-existing SSH host (manual / persistent).

Every cloud resource provisioned through `FleetGuard` is tracked and deleted automatically
on clean exit, exception, `SIGINT`, or `SIGTERM`.
"""

from __future__ import annotations

import atexit
import json
import os
import shlex
import signal
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

CODE_ROOT = Path(__file__).resolve().parents[1]
REPO_ROOT = CODE_ROOT.parent

DEFAULT_RUNPOD_IMAGE = "runpod/pytorch:1.0.2-cu1281-torch280-ubuntu2404"

# Priority order tuned for MCTS (vCPU / $ with >=24GB/16GB GPU):
DEFAULT_RUNPOD_GPU_PREFERENCE: Tuple[Tuple[str, str], ...] = (
    ("NVIDIA GeForce RTX 3090", "SECURE"),
    ("NVIDIA RTX PRO 4000 Blackwell", "SECURE"),
    ("NVIDIA RTX PRO 4500 Blackwell", "SECURE"),
    ("NVIDIA GeForce RTX 5080", "COMMUNITY"),
    ("NVIDIA GeForce RTX 4090", "SECURE"),
    ("NVIDIA RTX 6000 Ada Generation", "COMMUNITY"),
    ("NVIDIA L40S", "SECURE"),
    ("NVIDIA GeForce RTX 4090", "COMMUNITY"),
)


def resolve_runpod_token() -> str:
    """Resolve RunPod API token from process env or Windows User/Machine registry without printing it."""
    for key in ("RUNPOD_TOKEN", "runpod_token", "RUNPOD_API_KEY", "runpod_api_key"):
        val = os.environ.get(key)
        if val and val.strip():
            return val.strip()
    if sys.platform == "win32":
        try:
            import winreg

            for hive, subkey in (
                (winreg.HKEY_CURRENT_USER, r"Environment"),
                (winreg.HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
            ):
                try:
                    with winreg.OpenKey(hive, subkey) as k:
                        for name in ("runpod_token", "RUNPOD_TOKEN", "RUNPOD_API_KEY"):
                            try:
                                val, _ = winreg.QueryValueEx(k, name)
                                if val and str(val).strip():
                                    return str(val).strip()
                            except FileNotFoundError:
                                continue
                except OSError:
                    continue
        except Exception:
            pass
    raise RuntimeError(
        "RunPod API token not found. Set the `runpod_token` or `RUNPOD_TOKEN` environment variable."
    )


@dataclass
class FleetHost:
    """Unified descriptor for a local or remote MCTS worker host."""

    id: str
    kind: str  # "local" | "hetzner" | "runpod" | "ssh"
    workers: int
    cli_bin: str
    cards_json: str
    work_dir: str
    repo_dir: str
    use_gpu_server: bool = False
    gpu_port: int = 19740
    gpu_dtype: str = "fp16"
    ssh_host: Optional[str] = None  # e.g. "root@1.2.3.4"
    ssh_port: int = 22
    ssh_key: Optional[str] = None
    cloud_id: Optional[str] = None  # Hetzner server name or RunPod pod id
    cost_per_hr: float = 0.0
    extra_env: Dict[str, str] = field(default_factory=dict)

    @property
    def is_local(self) -> bool:
        return self.kind == "local"

    def ssh_base_cmd(self) -> List[str]:
        assert self.ssh_host, f"Host {self.id} missing ssh_host"
        null_kh = "NUL" if sys.platform == "win32" else "/dev/null"
        cmd = [
            "ssh",
            "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=no",
            "-o", f"UserKnownHostsFile={null_kh}",
            "-o", "LogLevel=ERROR",
            "-o", "ConnectTimeout=15",
            "-o", "ServerAliveInterval=20",
            "-o", "ServerAliveCountMax=3",
            "-p", str(self.ssh_port),
        ]
        if self.ssh_key:
            cmd += ["-i", str(self.ssh_key)]
        cmd.append(self.ssh_host)
        return cmd

    def scp_base_cmd(self) -> List[str]:
        assert self.ssh_host, f"Host {self.id} missing ssh_host"
        null_kh = "NUL" if sys.platform == "win32" else "/dev/null"
        cmd = [
            "scp",
            "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=no",
            "-o", f"UserKnownHostsFile={null_kh}",
            "-o", "LogLevel=ERROR",
            "-o", "ConnectTimeout=15",
            "-P", str(self.ssh_port),
        ]
        if self.ssh_key:
            cmd += ["-i", str(self.ssh_key)]
        return cmd

    def run_ssh(self, remote_cmd: str, *, check: bool = True, timeout: Optional[float] = 180.0) -> subprocess.CompletedProcess:
        cmd = self.ssh_base_cmd() + [remote_cmd]
        return subprocess.run(
            cmd,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=check,
            timeout=timeout,
        )

    def upload_files(self, local_paths: Sequence[Path], remote_dir: str, *, timeout: float = 300.0) -> None:
        if self.is_local:
            dst = Path(remote_dir)
            dst.mkdir(parents=True, exist_ok=True)
            import shutil

            for p in local_paths:
                target = dst / p.name
                if p.resolve() != target.resolve():
                    shutil.copy2(p, target)
            return
        self.run_ssh(f"mkdir -p {shlex.quote(remote_dir)}", check=True, timeout=60.0)
        cmd = self.scp_base_cmd() + [str(p) for p in local_paths] + [f"{self.ssh_host}:{remote_dir}/"]
        res = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        if res.returncode != 0:
            raise RuntimeError(f"[{self.id}] scp upload failed: {res.stderr[-600:]}")

    def download_file(self, remote_path: str, local_path: Path, *, timeout: float = 300.0) -> None:
        if self.is_local:
            import shutil

            src = Path(remote_path)
            if src.resolve() != local_path.resolve():
                local_path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(src, local_path)
            return
        local_path.parent.mkdir(parents=True, exist_ok=True)
        cmd = self.scp_base_cmd() + [f"{self.ssh_host}:{remote_path}", str(local_path)]
        res = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        if res.returncode != 0:
            raise RuntimeError(f"[{self.id}] scp download failed: {res.stderr[-600:]}")


class LocalGpuServerHandle:
    """Manages a local `gpu_eval_server.py` subprocess with safe stdout draining and pause/resume."""

    def __init__(
        self,
        *,
        port: int = 19740,
        dtype: str = "fp16",
        buckets: str = "4,6,8,12,16,24,32,48,64,96,128",
        target_batch: int = 64,
        batch_wait_ms: float = 0.0,
        model_dirs: Sequence[Path] = (),
        preload: Sequence[Path] = (),
        max_slots: int = 8,
    ):
        self.port = port
        self.dtype = dtype
        self.buckets = buckets
        self.target_batch = target_batch
        self.batch_wait_ms = batch_wait_ms
        self.model_dirs = [Path(d) for d in model_dirs]
        self.preload = [Path(p) for p in preload]
        self.max_slots = max_slots
        self._proc: Optional[subprocess.Popen] = None

    @property
    def addr(self) -> str:
        return f"127.0.0.1:{self.port}"

    def start(self, *, preload_override: Optional[Sequence[Path]] = None, timeout: float = 90.0) -> None:
        if self._proc is not None and self._proc.poll() is None:
            return
        env = os.environ.copy()
        env["PYTHONPATH"] = str(CODE_ROOT)
        env["PYTHONUNBUFFERED"] = "1"
        cmd = [
            sys.executable,
            "-u",
            str(CODE_ROOT / "tools" / "gpu_eval_server.py"),
            "--host", "127.0.0.1",
            "--port", str(self.port),
            "--dtype", self.dtype,
            "--buckets", self.buckets,
            "--target-batch", str(self.target_batch),
            "--batch-wait-ms", str(self.batch_wait_ms),
            "--max-slots", str(self.max_slots),
            "--stats-interval", "60",
        ]
        if self.model_dirs:
            cmd += ["--model-dirs", *[str(d) for d in self.model_dirs]]
        pl = list(preload_override) if preload_override is not None else self.preload
        if pl:
            cmd += ["--preload", *[str(p) for p in pl]]

        proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self._proc = proc
        ready = threading.Event()
        err_lines: List[str] = []

        def _drain() -> None:
            assert proc.stdout is not None
            for line in proc.stdout:
                txt = line.rstrip()
                if "Loaded slot" in txt or "Listening on" in txt or "ERROR" in txt or "Evicted" in txt:
                    print(f"  [local-gpu] {txt}", flush=True)
                if "Listening on" in txt:
                    ready.set()
                elif not ready.is_set():
                    err_lines.append(txt)

        threading.Thread(target=_drain, name="local-gpu-drain", daemon=True).start()
        if not ready.wait(timeout=timeout):
            self.stop()
            tail = "\n".join(err_lines[-15:])
            raise RuntimeError(f"Local gpu_eval_server.py failed to start on port {self.port}:\n{tail}")

    def stop(self) -> None:
        proc = self._proc
        self._proc = None
        if proc is None:
            return
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


class RunPodClient:
    """Minimal zero-dependency RunPod GraphQL API client for high-vCPU GPU pod lifecycle."""

    API_URL = "https://api.runpod.io/graphql"

    def __init__(self, token: Optional[str] = None):
        self._token = token or resolve_runpod_token()

    def _gql(self, query: str, variables: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
        payload: Dict[str, Any] = {"query": query}
        if variables:
            payload["variables"] = variables
        req = urllib.request.Request(
            f"{self.API_URL}?api_key={self._token}",
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json", "User-Agent": "digimon-fleet/1.0"},
        )
        with urllib.request.urlopen(req, timeout=30) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        if data.get("errors"):
            raise RuntimeError(f"RunPod GraphQL error: {data['errors']}")
        return data["data"]

    def list_pods(self) -> List[Dict[str, Any]]:
        q = """
        {
          myself {
            clientBalance
            currentSpendPerHr
            pods {
              id
              name
              desiredStatus
              costPerHr
              vcpuCount
              memoryInGb
              runtime {
                uptimeInSeconds
                ports { ip isIpPublic privatePort publicPort type }
              }
              machine { gpuDisplayName }
            }
          }
        }
        """
        return self._gql(q)["myself"]["pods"] or []

    def get_pod(self, pod_id: str) -> Optional[Dict[str, Any]]:
        q = """
        query($id: String!) {
          pod(input: { podId: $id }) {
            id
            name
            desiredStatus
            costPerHr
            vcpuCount
            memoryInGb
            runtime {
              uptimeInSeconds
              ports { ip isIpPublic privatePort publicPort type }
            }
            machine { gpuDisplayName }
          }
        }
        """
        return self._gql(q, {"id": pod_id}).get("pod")

    def find_best_available_gpu(
        self,
        *,
        min_vcpu: int = 24,
        max_price_per_hr: float = 1.25,
        preferred: Sequence[Tuple[str, str]] = DEFAULT_RUNPOD_GPU_PREFERENCE,
    ) -> List[Dict[str, Any]]:
        """Query live stock and return ordered list of viable `(gpu_type_id, cloud_type, price, vcpu)` candidates."""
        q = """
        query($minVcpu: Int!) {
          gpuTypes {
            id
            displayName
            memoryInGb
            sec: lowestPrice(input: { gpuCount: 1, minVcpuCount: $minVcpu, secureCloud: true }) {
              uninterruptablePrice minVcpu minMemory stockStatus
            }
            comm: lowestPrice(input: { gpuCount: 1, minVcpuCount: $minVcpu, secureCloud: false }) {
              uninterruptablePrice minVcpu minMemory stockStatus
            }
          }
        }
        """
        gpu_types = self._gql(q, {"minVcpu": int(min_vcpu)})["gpuTypes"]
        by_id = {g["id"]: g for g in gpu_types}

        candidates: List[Dict[str, Any]] = []
        seen: set[Tuple[str, str]] = set()
        for gid, cloud in preferred:
            g = by_id.get(gid)
            if not g:
                continue
            slot = g.get("sec" if cloud == "SECURE" else "comm") or {}
            price = slot.get("uninterruptablePrice")
            if price is not None and float(price) <= max_price_per_hr:
                candidates.append(
                    {
                        "gpu_type_id": gid,
                        "display_name": g["displayName"],
                        "cloud_type": cloud,
                        "price_per_hr": float(price),
                        "min_vcpu": int(slot.get("minVcpu") or min_vcpu),
                        "stock": slot.get("stockStatus") or "Unknown",
                    }
                )
                seen.add((gid, cloud))

        # Add any other affordable >=min_vcpu, >=12GB VRAM options as fallback; prefer SECURE over COMMUNITY.
        extras: List[Dict[str, Any]] = []
        for g in gpu_types:
            if int(g.get("memoryInGb") or 0) < 12:
                continue
            for cloud, key in (("SECURE", "sec"), ("COMMUNITY", "comm")):
                if (g["id"], cloud) in seen:
                    continue
                slot = g.get(key) or {}
                price = slot.get("uninterruptablePrice")
                if price is not None and 0.05 < float(price) <= max_price_per_hr:
                    extras.append(
                        {
                            "gpu_type_id": g["id"],
                            "display_name": g["displayName"],
                            "cloud_type": cloud,
                            "price_per_hr": float(price),
                            "min_vcpu": int(slot.get("minVcpu") or min_vcpu),
                            "stock": slot.get("stockStatus") or "Unknown",
                        }
                    )
        extras.sort(key=lambda x: (0 if x["cloud_type"] == "SECURE" else 1, x["price_per_hr"]))
        return candidates + extras

    def create_pod(
        self,
        *,
        name: str,
        gpu_type_id: str,
        cloud_type: str,
        ssh_pub_key: str,
        min_vcpu: int = 24,
        min_memory_gb: int = 32,
        container_disk_gb: int = 40,
        volume_gb: int = 40,
        image_name: str = DEFAULT_RUNPOD_IMAGE,
    ) -> Dict[str, Any]:
        q = """
        mutation($input: PodFindAndDeployOnDemandInput!) {
          podFindAndDeployOnDemand(input: $input) {
            id
            name
            costPerHr
            vcpuCount
            memoryInGb
            machine { gpuDisplayName }
          }
        }
        """
        inp = {
            "cloudType": cloud_type,
            "gpuCount": 1,
            "volumeInGb": int(volume_gb),
            "containerDiskInGb": int(container_disk_gb),
            "minVcpuCount": int(min_vcpu),
            "minMemoryInGb": int(min_memory_gb),
            "gpuTypeId": gpu_type_id,
            "name": name,
            "imageName": image_name,
            "ports": "22/tcp",
            "volumeMountPath": "/workspace",
            "startSsh": True,
            "env": [{"key": "PUBLIC_KEY", "value": ssh_pub_key.strip()}],
        }
        return self._gql(q, {"input": inp})["podFindAndDeployOnDemand"]

    def wait_for_ssh(self, pod_id: str, *, timeout: float = 240.0) -> Tuple[str, int, int]:
        """Poll until RunPod assigns a public IP + TCP port for port 22. Returns (ip, port, vcpu_count)."""
        deadline = time.time() + timeout
        while time.time() < deadline:
            pod = self.get_pod(pod_id)
            if pod and pod.get("runtime"):
                for p in pod["runtime"].get("ports") or []:
                    if p.get("privatePort") == 22 and p.get("isIpPublic") and p.get("ip") and p.get("publicPort"):
                        return str(p["ip"]), int(p["publicPort"]), int(pod.get("vcpuCount") or 24)
            time.sleep(3.0)
        raise TimeoutError(f"RunPod pod {pod_id} did not expose SSH port 22 within {timeout:.0f}s")

    def terminate_pod(self, pod_id: str) -> None:
        q = """
        mutation($id: String!) {
          podTerminate(input: { podId: $id })
        }
        """
        self._gql(q, {"id": pod_id})


class HetznerClient:
    """Thin wrapper around the `hcloud` CLI for ephemeral CPU nodes."""

    def create_server(
        self,
        *,
        name: str,
        server_type: str = "ccx63",
        location: str = "hel1",
        image: str = "ubuntu-24.04",
        ssh_key_name: str = "digimon-deploy",
    ) -> Tuple[str, str]:
        """Create a Hetzner server and return (name, ipv4)."""
        cmd = [
            "hcloud", "server", "create",
            "--name", name,
            "--type", server_type,
            "--image", image,
            "--location", location,
            "--ssh-key", ssh_key_name,
            "-o", "json",
        ]
        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"hcloud server create {name} ({server_type}) failed: {res.stderr.strip()}")
        data = json.loads(res.stdout)
        srv = data.get("server", data)
        ip = srv["public_net"]["ipv4"]["ip"]
        return name, str(ip)

    def delete_server(self, name: str) -> None:
        subprocess.run(["hcloud", "server", "delete", name], capture_output=True, text=True)

    def list_servers(self) -> List[Dict[str, Any]]:
        res = subprocess.run(["hcloud", "server", "list", "-o", "json"], capture_output=True, text=True)
        if res.returncode != 0:
            return []
        return json.loads(res.stdout or "[]")


class FleetGuard:
    """Context manager guaranteeing every provisioned Hetzner server, RunPod pod, and local GPU server is torn down."""

    def __init__(
        self,
        *,
        runpod_client: Optional[RunPodClient] = None,
        hetzner_client: Optional[HetznerClient] = None,
        keep_cloud: bool = False,
    ):
        self.runpod = runpod_client
        self.hetzner = hetzner_client or HetznerClient()
        self.keep_cloud = keep_cloud
        self.hosts: List[FleetHost] = []
        self.local_gpu: Optional[LocalGpuServerHandle] = None
        self._provisioned_hetzner: List[str] = []
        self._provisioned_runpod: List[str] = []
        self._cleaned = False
        self._lock = threading.Lock()
        self._prev_sigint = None
        self._prev_sigterm = None

    def track_hetzner(self, name: str) -> None:
        with self._lock:
            if name not in self._provisioned_hetzner:
                self._provisioned_hetzner.append(name)

    def track_runpod(self, pod_id: str) -> None:
        with self._lock:
            if pod_id not in self._provisioned_runpod:
                self._provisioned_runpod.append(pod_id)

    def register_host(self, host: FleetHost) -> None:
        self.hosts.append(host)

    def terminate_host(self, host: FleetHost) -> None:
        """Immediately terminate a single failed cloud host and stop billing on it."""
        if self.keep_cloud or host.is_local or not host.cloud_resource_id:
            return
        res_id = host.cloud_resource_id
        with self._lock:
            if host.kind == "runpod" and res_id in self._provisioned_runpod:
                self._provisioned_runpod.remove(res_id)
            elif host.kind == "hetzner" and res_id in self._provisioned_hetzner:
                self._provisioned_hetzner.remove(res_id)
        try:
            if host.kind == "runpod":
                if self.runpod is None:
                    self.runpod = RunPodClient()
                print(f"[fleet] Immediately terminating unhealthy RunPod pod {res_id} ({host.id})...", flush=True)
                self.runpod.terminate_pod(res_id)
            elif host.kind == "hetzner":
                print(f"[fleet] Immediately deleting unhealthy Hetzner server {res_id} ({host.id})...", flush=True)
                self.hetzner.delete_server(res_id)
        except Exception as exc:
            print(f"[fleet] Warning terminating unhealthy host {host.id}: {exc}", flush=True)

    def __enter__(self) -> "FleetGuard":
        atexit.register(self.cleanup)

        def _sig_handler(signum, _frame):
            print(f"\n[fleet] Received signal {signum}; tearing down fleet cleanly...", flush=True)
            self.cleanup()
            raise SystemExit(128 + signum)

        try:
            self._prev_sigint = signal.signal(signal.SIGINT, _sig_handler)
            self._prev_sigterm = signal.signal(signal.SIGTERM, _sig_handler)
        except ValueError:
            # Signal registration only allowed on main thread (e.g., pytest worker threads).
            pass
        return self

    def __exit__(self, exc_type, exc_val, exc_tb) -> None:
        self.cleanup()
        try:
            if self._prev_sigint is not None:
                signal.signal(signal.SIGINT, self._prev_sigint)
            if self._prev_sigterm is not None:
                signal.signal(signal.SIGTERM, self._prev_sigterm)
        except ValueError:
            pass

    def cleanup(self) -> None:
        with self._lock:
            if self._cleaned:
                return
            self._cleaned = True
            hz_names = list(self._provisioned_hetzner)
            rp_ids = list(self._provisioned_runpod)

        if self.local_gpu is not None:
            try:
                self.local_gpu.stop()
            except Exception as exc:
                print(f"[fleet] Warning stopping local GPU server: {exc}", flush=True)

        # Stop remote gpu_eval_server processes cleanly if keeping cloud
        if self.keep_cloud:
            print("[fleet] --keep-cloud set; skipping cloud deletion.", flush=True)
            return

        for name in hz_names:
            try:
                print(f"[fleet] Deleting Hetzner server {name}...", flush=True)
                self.hetzner.delete_server(name)
            except Exception as exc:
                print(f"[fleet] ERROR deleting Hetzner server {name}: {exc}", flush=True)

        for pod_id in rp_ids:
            try:
                if self.runpod is None:
                    self.runpod = RunPodClient()
                print(f"[fleet] Terminating RunPod pod {pod_id}...", flush=True)
                self.runpod.terminate_pod(pod_id)
            except Exception as exc:
                print(f"[fleet] ERROR terminating RunPod pod {pod_id}: {exc}", flush=True)

        if hz_names:
            rem_hz = [s.get("name") for s in self.hetzner.list_servers()]
            print(f"[fleet] Hetzner servers remaining: {rem_hz}", flush=True)
        if rp_ids and self.runpod is not None:
            try:
                rem_rp = [p.get("id") for p in self.runpod.list_pods()]
                print(f"[fleet] RunPod pods remaining: {rem_rp}", flush=True)
            except Exception:
                pass


def wait_for_ssh_ready(host: FleetHost, *, timeout: float = 180.0) -> None:
    """Poll until `ssh ... echo ok` succeeds."""
    deadline = time.time() + timeout
    last_err = ""
    while time.time() < deadline:
        try:
            res = host.run_ssh("echo READY", check=False, timeout=15)
            if res.returncode == 0 and "READY" in res.stdout:
                return
            last_err = res.stderr.strip()
        except Exception as exc:
            last_err = str(exc)
        time.sleep(3.0)
    raise TimeoutError(f"[{host.id}] SSH not ready within {timeout:.0f}s: {last_err[-200:]}")


def create_repo_source_tarball(out_tar: Path) -> Path:
    """Create a compact tarball of Rust sources + Python tools + cards/data needed to compile/run on Linux."""
    import io
    import tarfile

    include_paths = [
        "Cargo.lock",
        "code/digimon-engine",
        "code/digimon-engine-cli",
        "code/digimon-engine-py",
        "code/digimon-dsl",
        "code/digimon_gym",
        "code/card_data_reader.py",
        "code/data_paths.py",
        "code/model_contract.py",
        "code/tools",
        "data/cards.json",
        "data/tested_cards.json",
        "data/deck_formats.json",
        "data/card_admissibility.json",
        "data/mechanics_readiness.json",
        "data/card_sources/observations/official",
    ]
    minimal_workspace_toml = (
        '[workspace]\n'
        'members = [\n'
        '    "code/digimon-dsl",\n'
        '    "code/digimon-engine",\n'
        '    "code/digimon-engine-cli",\n'
        '    "code/digimon-engine-py",\n'
        ']\n'
        'resolver = "2"\n\n'
        '[profile.release]\n'
        'strip = true\n'
    ).encode("utf-8")

    out_tar.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(out_tar, "w:gz", compresslevel=1) as tf:
        ti = tarfile.TarInfo(name="Cargo.toml")
        ti.size = len(minimal_workspace_toml)
        tf.addfile(ti, io.BytesIO(minimal_workspace_toml))
        for rel in include_paths:
            full = REPO_ROOT / rel
            if not full.exists():
                continue
            tf.add(
                full,
                arcname=rel,
                filter=lambda info: None
                if any(part in ("target", "__pycache__", ".git", "node_modules") for part in Path(info.name).parts)
                else info,
            )
    return out_tar


def bootstrap_linux_host(
    host: FleetHost,
    *,
    repo_tar: Path,
    prebuilt_cli_bin: Optional[Path] = None,
    prebuilt_py_wheel: Optional[Path] = None,
    build_cli_here: bool = False,
    build_py_wheel_here: bool = False,
) -> Tuple[Optional[Path], Optional[Path]]:
    """Upload minimal repo tarball to a Linux host, install/build `digimon-engine-cli` (+ PyO3 wheel on GPU hosts)."""
    wait_for_ssh_ready(host, timeout=180.0)
    print(f"[{host.id}] SSH ready ({host.ssh_host}:{host.ssh_port}); bootstrapping...", flush=True)
    host.run_ssh(
        f"mkdir -p {shlex.quote(host.repo_dir)} {shlex.quote(host.work_dir)}/models {shlex.quote(host.work_dir)}/bin",
        check=True,
    )
    host.upload_files([repo_tar], host.work_dir)
    host.run_ssh(
        f"tar -xzf {shlex.quote(host.work_dir)}/{shlex.quote(repo_tar.name)} -C {shlex.quote(host.repo_dir)} "
        f"&& rm -f {shlex.quote(host.work_dir)}/{shlex.quote(repo_tar.name)}",
        check=True,
    )

    if prebuilt_cli_bin is not None and prebuilt_cli_bin.is_file():
        cli_parent = str(Path(host.cli_bin).parent).replace("\\", "/")
        host.upload_files([prebuilt_cli_bin], cli_parent)
        if prebuilt_cli_bin.name != Path(host.cli_bin).name:
            host.run_ssh(
                f"mv -f {shlex.quote(cli_parent + '/' + prebuilt_cli_bin.name)} {shlex.quote(host.cli_bin)}",
                check=True,
            )
        host.run_ssh(f"chmod +x {shlex.quote(host.cli_bin)}", check=True)
    elif build_cli_here:
        build_cmd = (
            "set -e; "
            "if ! command -v cargo >/dev/null 2>&1; then "
            "  apt-get update -qq && apt-get install -y -qq build-essential pkg-config libssl-dev curl >/dev/null; "
            "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null; "
            "fi; "
            "export PATH=\"$HOME/.cargo/bin:$PATH\"; "
            f"cd {shlex.quote(host.repo_dir)} && "
            "cargo build --release -p digimon-engine-cli && "
            f"mkdir -p {shlex.quote(str(Path(host.cli_bin).parent).replace(chr(92), '/'))} && "
            f"cp target/release/digimon-engine-cli {shlex.quote(host.cli_bin)} && "
            f"chmod +x {shlex.quote(host.cli_bin)}"
        )
        print(f"[{host.id}] Compiling release digimon-engine-cli (once for Linux fleet)...", flush=True)
        res = host.run_ssh(build_cmd, check=False, timeout=900)
        if res.returncode != 0:
            raise RuntimeError(f"[{host.id}] Remote cargo build failed:\n{res.stderr[-1200:]}")
        local_bin = repo_tar.parent / "digimon-engine-cli-linux-x86_64"
        host.download_file(host.cli_bin, local_bin)
        print(f"[{host.id}] Compiled & cached portable Linux binary ({local_bin.stat().st_size / 1e6:.1f} MB)", flush=True)
        prebuilt_cli_bin = local_bin

    if host.use_gpu_server:
        # Install SB3/sb3_contrib + digimon_engine Python wheel for gpu_eval_server.py
        # Ubuntu 24.04 enforces PEP 668 on system pip, so pass --break-system-packages inside container.
        dep_cmd = (
            "python3 -c 'import torch, sb3_contrib, stable_baselines3' 2>/dev/null || "
            "pip install -q --no-cache-dir --break-system-packages stable-baselines3 sb3-contrib gymnasium"
        )
        res = host.run_ssh(dep_cmd, check=False, timeout=300)
        if res.returncode != 0:
            raise RuntimeError(f"[{host.id}] Python GPU deps install failed:\n{res.stderr[-800:]}")
    else:
        # CPU-only hosts still need numpy for self-play shard truncation checks.
        res = host.run_ssh(
            "python3 -c 'import numpy' 2>/dev/null || (apt-get update -qq && apt-get install -y -qq python3-numpy >/dev/null)",
            check=False,
            timeout=180,
        )
        if res.returncode != 0:
            raise RuntimeError(f"[{host.id}] python3-numpy install failed:\n{res.stderr[-600:]}")

    if host.use_gpu_server:

        if prebuilt_py_wheel is not None and prebuilt_py_wheel.is_file():
            host.upload_files([prebuilt_py_wheel], f"{host.work_dir}/bin")
            res = host.run_ssh(
                f"pip install -q --break-system-packages --force-reinstall {shlex.quote(host.work_dir + '/bin/' + prebuilt_py_wheel.name)}",
                check=False,
                timeout=120,
            )
            if res.returncode != 0:
                raise RuntimeError(f"[{host.id}] Wheel install failed:\n{res.stderr[-600:]}")
        elif build_py_wheel_here:
            print(f"[{host.id}] Building digimon_engine Python wheel (reusing target/release)...", flush=True)
            whl_cmd = (
                "set -e; "
                "if ! command -v cargo >/dev/null 2>&1; then "
                "  apt-get update -qq && apt-get install -y -qq build-essential pkg-config libssl-dev curl python3-dev >/dev/null; "
                "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null; "
                "fi; "
                "export PATH=\"$HOME/.cargo/bin:$PATH\"; "
                "pip install -q --no-cache-dir --break-system-packages maturin; "
                f"cd {shlex.quote(host.repo_dir)} && "
                "maturin build --release -m code/digimon-engine-py/Cargo.toml --interpreter python3 --out /tmp/digimon_wheels && "
                "pip install -q --break-system-packages --force-reinstall /tmp/digimon_wheels/*.whl && "
                "ls -1 /tmp/digimon_wheels/*.whl | head -n 1"
            )
            res = host.run_ssh(whl_cmd, check=False, timeout=600)
            if res.returncode != 0:
                raise RuntimeError(f"[{host.id}] Remote maturin build failed:\n{res.stderr[-1000:]}")
            remote_whl = res.stdout.strip().splitlines()[-1].strip()
            local_whl = repo_tar.parent / Path(remote_whl).name
            host.download_file(remote_whl, local_whl)
            print(f"[{host.id}] Built & cached Python wheel ({local_whl.name})", flush=True)
            prebuilt_py_wheel = local_whl

    return prebuilt_cli_bin, prebuilt_py_wheel


def start_remote_gpu_server(
    host: FleetHost,
    *,
    model_dirs: Sequence[str],
    preload: Sequence[str] = (),
    buckets: str = "4,6,8,12,16,24,32,48,64,96,128,192",
    max_slots: int = 8,
) -> None:
    """Start (or restart) `gpu_eval_server.py` on a remote GPU host and wait until listening."""
    assert host.use_gpu_server and not host.is_local
    log_path = f"{host.work_dir}/gpu_eval_server.log"
    pid_path = f"{host.work_dir}/gpu_eval_server.pid"
    args = [
        "python3", "-u", f"{host.repo_dir}/code/tools/gpu_eval_server.py",
        "--host", "127.0.0.1",
        "--port", str(host.gpu_port),
        "--dtype", host.gpu_dtype,
        "--buckets", buckets,
        "--target-batch", "64",
        "--batch-wait-ms", "0.0",
        "--max-slots", str(max_slots),
        "--stats-interval", "60",
    ]
    if model_dirs:
        args += ["--model-dirs", *model_dirs]
    if preload:
        args += ["--preload", *preload]
    launch = (
        f"if [ -f {shlex.quote(pid_path)} ]; then kill $(cat {shlex.quote(pid_path)}) 2>/dev/null || true; fi; "
        f"rm -f {shlex.quote(log_path)} {shlex.quote(pid_path)}; "
        f"PYTHONPATH={shlex.quote(host.repo_dir + '/code')} nohup "
        + " ".join(shlex.quote(a) for a in args)
        + f" > {shlex.quote(log_path)} 2>&1 < /dev/null & "
        f"SRVPID=$!; echo $SRVPID > {shlex.quote(pid_path)}; "
        f"for i in $(seq 1 90); do "
        f"  grep -q 'Listening on' {shlex.quote(log_path)} && echo GPU_READY && exit 0; "
        f"  if ! kill -0 $SRVPID 2>/dev/null; then cat {shlex.quote(log_path)}; exit 1; fi; "
        f"  sleep 1; "
        f"done; "
        f"tail -n 40 {shlex.quote(log_path)}; exit 1"
    )
    res = host.run_ssh(launch, check=False, timeout=150)
    if res.returncode != 0 or "GPU_READY" not in res.stdout:
        raise RuntimeError(
            f"[{host.id}] Remote gpu_eval_server failed (rc={res.returncode}):\n"
            f"STDOUT:\n{res.stdout[-1200:]}\nSTDERR:\n{res.stderr[-600:]}"
        )
    print(f"[{host.id}] Remote gpu_eval_server listening on 127.0.0.1:{host.gpu_port} ({host.gpu_dtype})", flush=True)


def provision_fleet(
    guard: FleetGuard,
    *,
    local_gpu_workers: int = 14,
    local_cli_bin: Path = Path(r"E:\cargo-target\mlp_lstm_model_distillation\release\digimon-engine-cli.exe"),
    local_work_dir: Path = Path(r"E:\digimon-runs\fleet_local_work"),
    hetzner_spec: Optional[str] = None,  # e.g. "ccx63:1" or "ccx53:2"
    hetzner_location: str = "hel1",
    hetzner_ssh_key_name: str = "digimon-deploy",
    runpod_count: int = 0,
    runpod_min_vcpu: int = 24,
    runpod_max_price: float = 1.25,
    ssh_key_path: Path = Path.home() / ".ssh" / "digimon_deploy",
    ssh_pub_key_path: Path = Path.home() / ".ssh" / "digimon_deploy.pub",
    extra_ssh_hosts: Sequence[FleetHost] = (),
    run_tag: str = "fleet",
) -> List[FleetHost]:
    """Provision requested local + Hetzner + RunPod hosts and register all cloud nodes with `guard`."""
    hosts: List[FleetHost] = []

    if local_gpu_workers > 0:
        local_work_dir.mkdir(parents=True, exist_ok=True)
        h_local = FleetHost(
            id="local-4070",
            kind="local",
            workers=int(local_gpu_workers),
            cli_bin=str(local_cli_bin),
            cards_json=str(REPO_ROOT / "data" / "cards.json"),
            work_dir=str(local_work_dir),
            repo_dir=str(REPO_ROOT),
            use_gpu_server=True,
            gpu_port=19740,
            gpu_dtype="fp16",
            cost_per_hr=0.0,
        )
        hosts.append(h_local)
        guard.register_host(h_local)

    for eh in extra_ssh_hosts:
        hosts.append(eh)
        guard.register_host(eh)

    ts_tag = f"{run_tag}-{int(time.time()) % 100000}"

    # 1. Provision RunPod high-vCPU GPU pods (Ubuntu 22.04 — also ideal for portable glibc 2.35 Rust build!)
    if runpod_count > 0:
        if not ssh_pub_key_path.is_file():
            raise FileNotFoundError(f"SSH public key missing for RunPod provisioning: {ssh_pub_key_path}")
        ssh_pub = ssh_pub_key_path.read_text(encoding="utf-8").strip()
        rp = guard.runpod or RunPodClient()
        guard.runpod = rp
        candidates = rp.find_best_available_gpu(min_vcpu=runpod_min_vcpu, max_price_per_hr=runpod_max_price)
        if not candidates:
            raise RuntimeError(
                f"No RunPod GPU pods available with >= {runpod_min_vcpu} vCPUs under ${runpod_max_price:.2f}/hr."
            )
        print(
            f"[fleet] RunPod candidates (>= {runpod_min_vcpu} vCPU, <= ${runpod_max_price:.2f}/hr): "
            + ", ".join(f"{c['display_name']}({c['cloud_type']} ${c['price_per_hr']:.2f} {c['min_vcpu']}v)" for c in candidates[:5]),
            flush=True,
        )
        for idx in range(runpod_count):
            pod = None
            last_err = None
            for cand in candidates:
                pod_name = f"digimon-{ts_tag}-rp{idx+1}"
                try:
                    pod = rp.create_pod(
                        name=pod_name,
                        gpu_type_id=cand["gpu_type_id"],
                        cloud_type=cand["cloud_type"],
                        ssh_pub_key=ssh_pub,
                        min_vcpu=runpod_min_vcpu,
                    )
                    guard.track_runpod(pod["id"])
                    print(
                        f"[fleet] Created RunPod pod {pod['id']} ({cand['display_name']} {cand['cloud_type']} "
                        f"${pod.get('costPerHr', cand['price_per_hr']):.2f}/hr, vcpu={pod.get('vcpuCount')})",
                        flush=True,
                    )
                    break
                except Exception as exc:
                    last_err = exc
                    print(f"[fleet] RunPod {cand['display_name']} ({cand['cloud_type']}) unavailable: {exc}", flush=True)
            if pod is None:
                # Re-query fresh stock once (recently released capacity often returns within ~15s)
                time.sleep(10.0)
                fresh = rp.find_best_available_gpu(min_vcpu=runpod_min_vcpu, max_price_per_hr=runpod_max_price)
                for cand in fresh:
                    pod_name = f"digimon-{ts_tag}-rp{idx+1}"
                    try:
                        pod = rp.create_pod(
                            name=pod_name,
                            gpu_type_id=cand["gpu_type_id"],
                            cloud_type=cand["cloud_type"],
                            ssh_pub_key=ssh_pub,
                            min_vcpu=runpod_min_vcpu,
                        )
                        guard.track_runpod(pod["id"])
                        print(
                            f"[fleet] Created RunPod pod {pod['id']} ({cand['display_name']} {cand['cloud_type']} "
                            f"${pod.get('costPerHr', cand['price_per_hr']):.2f}/hr, vcpu={pod.get('vcpuCount')})",
                            flush=True,
                        )
                        break
                    except Exception as exc:
                        last_err = exc
            if pod is None:
                if idx > 0 or hosts:
                    print(
                        f"[fleet] Warning: only provisioned {idx}/{runpod_count} RunPod pod(s) "
                        f"({last_err}); continuing with available fleet.",
                        flush=True,
                    )
                    break
                raise RuntimeError(f"Failed to provision RunPod pod {idx+1}/{runpod_count}: {last_err}")

            ip, port, vcpus = rp.wait_for_ssh(pod["id"], timeout=240.0)
            # Leave 2 threads headroom for gpu_eval_server.py + OS
            workers = max(12, min(32, vcpus - 2 if vcpus >= 20 else vcpus))
            h_rp = FleetHost(
                id=f"runpod-{idx+1}",
                kind="runpod",
                workers=workers,
                cli_bin="/tmp/digimon/bin/digimon-engine-cli",
                cards_json="/tmp/digimon/repo/data/cards.json",
                work_dir="/tmp/digimon",
                repo_dir="/tmp/digimon/repo",
                use_gpu_server=True,
                gpu_port=19740,
                gpu_dtype="fp16",
                ssh_host=f"root@{ip}",
                ssh_port=port,
                ssh_key=str(ssh_key_path),
                cloud_id=pod["id"],
                cost_per_hr=float(pod.get("costPerHr") or 0.0),
            )
            hosts.append(h_rp)
            guard.register_host(h_rp)

    # 2. Provision Hetzner CPU server(s)
    if hetzner_spec:
        for part in hetzner_spec.split(","):
            part = part.strip()
            if not part:
                continue
            if ":" in part:
                stype, cnt_s = part.split(":", 1)
                cnt = int(cnt_s)
            else:
                stype, cnt = part, 1
            cores = {"ccx33": 8, "ccx43": 16, "ccx53": 32, "ccx63": 48}.get(stype, 32)
            cost = {"ccx33": 0.215, "ccx43": 0.429, "ccx53": 0.857, "ccx63": 1.286}.get(stype, 0.86)
            for idx in range(cnt):
                sname = f"digimon-{ts_tag}-hz{idx+1}"
                _, ip = guard.hetzner.create_server(
                    name=sname,
                    server_type=stype,
                    location=hetzner_location,
                    ssh_key_name=hetzner_ssh_key_name,
                )
                guard.track_hetzner(sname)
                print(f"[fleet] Created Hetzner {sname} ({stype}, {cores}c, ${cost:.3f}/hr) at {ip}", flush=True)
                h_hz = FleetHost(
                    id=f"hetzner-{stype}-{idx+1}",
                    kind="hetzner",
                    workers=cores,
                    cli_bin="/opt/digimon/bin/digimon-engine-cli",
                    cards_json="/opt/digimon/repo/data/cards.json",
                    work_dir="/opt/digimon",
                    repo_dir="/opt/digimon/repo",
                    use_gpu_server=False,
                    ssh_host=f"root@{ip}",
                    ssh_port=22,
                    ssh_key=str(ssh_key_path),
                    cloud_id=sname,
                    cost_per_hr=cost,
                )
                hosts.append(h_hz)
                guard.register_host(h_hz)

    return hosts
