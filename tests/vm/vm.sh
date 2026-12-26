#!/usr/bin/env bash
# Unprivileged QEMU/KVM VM manager for Gauntlet development and testing.
# Stores images and overlays in ~/.cache/gauntlet-vm (never inside the git repo).
#
# Usage:
#   tests/vm/vm.sh create [noble|plucky|resolute]
#   tests/vm/vm.sh start [name]
#   tests/vm/vm.sh wait-ssh [name]
#   tests/vm/vm.sh ssh [name] [-- cmd...]
#   tests/vm/vm.sh scp-to [name] <local-path> <remote-path>
#   tests/vm/vm.sh snapshot [name] <snap-name>
#   tests/vm/vm.sh restore [name] <snap-name>
#   tests/vm/vm.sh monitor [name] <qemu-monitor-cmd>
#   tests/vm/vm.sh stop [name]
#   tests/vm/vm.sh status [name]
set -euo pipefail

CACHE_DIR="${GAUNTLET_VM_DIR:-$HOME/.cache/gauntlet-vm}"
IMG_DIR="$CACHE_DIR/images"
VMS_DIR="$CACHE_DIR/vms"
KEY_FILE="$CACHE_DIR/id_ed25519"
DEFAULT_NAME="ubuntu-2404"
SSH_PORT="${GAUNTLET_VM_SSH_PORT:-2222}"
VM_RAM="${GAUNTLET_VM_RAM:-1024}"
VM_CPUS="${GAUNTLET_VM_CPUS:-2}"
VM_USER="tester"
VM_PASS="tester"

mkdir -p "$IMG_DIR" "$VMS_DIR"

ensure_ssh_key() {
    if [[ ! -f "$KEY_FILE" ]]; then
        ssh-keygen -t ed25519 -N "" -C "gauntlet-vm-test" -f "$KEY_FILE" >/dev/null
    fi
}

ssh_opts() {
    echo "-i $KEY_FILE -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5"
}

vm_dir() {
    echo "$VMS_DIR/${1:-$DEFAULT_NAME}"
}

is_running() {
    local dir
    dir="$(vm_dir "$1")"
    [[ -f "$dir/qemu.pid" ]] && kill -0 "$(cat "$dir/qemu.pid")" 2>/dev/null
}

monitor_cmd() {
    local name="$1"
    shift
    local sock
    sock="$(vm_dir "$name")/monitor.sock"
    if [[ ! -S "$sock" ]]; then
        echo "Monitor socket not found for $name: $sock" >&2
        exit 1
    fi
    python3 - "$sock" "$*" <<'PY'
import socket, sys, time
sock_path, cmd = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5.0)
s.connect(sock_path)
time.sleep(0.15)
try:
    s.recv(4096)
except socket.timeout:
    pass
s.sendall((cmd + "\n").encode())
time.sleep(0.4)
out = b""
while True:
    try:
        chunk = s.recv(4096)
        if not chunk:
            break
        out += chunk
    except socket.timeout:
        break
s.close()
print(out.decode(errors="replace").strip())
PY
}

cmd_create() {
    local release="${1:-noble}"
    local name="${2:-$DEFAULT_NAME}"
    local dir
    dir="$(vm_dir "$name")"
    mkdir -p "$dir"

    ensure_ssh_key
    local pubkey
    pubkey="$(cat "${KEY_FILE}.pub")"

    local img_name="${release}-server-cloudimg-amd64.img"
    local base_img="$IMG_DIR/$img_name"
    local base_url="https://cloud-images.ubuntu.com/${release}/current"

    if [[ ! -f "$base_img" ]]; then
        echo "==> Downloading ${img_name} and SHA256SUMS..."
        curl -fL --progress-bar "${base_url}/SHA256SUMS" -o "$IMG_DIR/${release}.SHA256SUMS"
        curl -fL --progress-bar "${base_url}/${img_name}" -o "${base_img}.part"
        (
            cd "$IMG_DIR"
            expected="$(grep " \*${img_name}\$" "${release}.SHA256SUMS" | awk '{print $1}')"
            actual="$(sha256sum "${img_name}.part" | awk '{print $1}')"
            if [[ -z "$expected" || "$expected" != "$actual" ]]; then
                echo "SHA256 mismatch for ${img_name}: expected=${expected} actual=${actual}" >&2
                rm -f "${img_name}.part"
                exit 1
            fi
            mv "${img_name}.part" "$img_name"
        )
        echo "==> SHA256 verified for ${img_name}"
    fi

    if is_running "$name"; then
        echo "VM '$name' is currently running; stop it before recreating." >&2
        exit 1
    fi

    echo "==> Creating 10G qcow2 overlay disk for VM '$name'..."
    rm -f "$dir/disk.qcow2" "$dir/seed.iso"
    qemu-img create -f qcow2 -F qcow2 -b "$base_img" "$dir/disk.qcow2" 10G >/dev/null

    # Cloud-init config mirrors a real Ubuntu Desktop admin model:
    # - desktop user `tester` in `sudo` group with password `tester` (NO NOPASSWD:ALL)
    # - root account locked (no root password)
    # - SSH key login enabled for automated tests
    cat > "$dir/user-data" <<EOF
#cloud-config
hostname: gauntlet-${name}
manage_etc_hosts: true
disable_root: true
ssh_pwauth: true
users:
  - name: ${VM_USER}
    gecos: Gauntlet Tester
    groups: [sudo]
    shell: /bin/bash
    lock_passwd: false
    plain_text_passwd: ${VM_PASS}
    ssh_authorized_keys:
      - ${pubkey}
runcmd:
  - rm -f /etc/sudoers.d/90-cloud-init-users
  - passwd -l root
  - timedatectl set-timezone UTC
EOF

    cat > "$dir/meta-data" <<EOF
instance-id: gauntlet-${name}-01
local-hostname: gauntlet-${name}
EOF

    cloud-localds "$dir/seed.iso" "$dir/user-data" "$dir/meta-data"
    echo "==> Created VM '$name' in $dir"
}

cmd_start() {
    local name="${1:-$DEFAULT_NAME}"
    local dir
    dir="$(vm_dir "$name")"
    if [[ ! -f "$dir/disk.qcow2" ]]; then
        echo "VM '$name' not found. Run: tests/vm/vm.sh create" >&2
        exit 1
    fi
    if is_running "$name"; then
        echo "VM '$name' is already running (PID $(cat "$dir/qemu.pid"))."
        return 0
    fi

    rm -f "$dir/monitor.sock" "$dir/serial.log"
    local accel_args=(-accel tcg)
    if [[ -r /dev/kvm && -w /dev/kvm ]]; then
        accel_args=(-enable-kvm -cpu host)
    fi

    qemu-system-x86_64 \
        "${accel_args[@]}" \
        -m "$VM_RAM" \
        -smp "$VM_CPUS" \
        -drive "file=$dir/disk.qcow2,format=qcow2,if=virtio" \
        -drive "file=$dir/seed.iso,format=raw,if=virtio,readonly=on" \
        -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:${SSH_PORT}-:22" \
        -device virtio-net-pci,netdev=net0 \
        -display none \
        -serial "file:$dir/serial.log" \
        -monitor "unix:$dir/monitor.sock,server,nowait" \
        -pidfile "$dir/qemu.pid" \
        -daemonize

    echo "==> Started VM '$name' (PID $(cat "$dir/qemu.pid"), SSH 127.0.0.1:${SSH_PORT})"
}

cmd_wait_ssh() {
    local name="${1:-$DEFAULT_NAME}"
    local deadline=$((SECONDS + 180))
    echo "==> Waiting for SSH on 127.0.0.1:${SSH_PORT}..."
    while (( SECONDS < deadline )); do
        # shellcheck disable=SC2046
        if ssh $(ssh_opts) -p "$SSH_PORT" "${VM_USER}@127.0.0.1" "cloud-init status --wait >/dev/null 2>&1 || true; echo ready" 2>/dev/null | grep -q ready; then
            echo "==> VM '$name' is SSH-ready."
            return 0
        fi
        sleep 2
    done
    echo "Timed out waiting for SSH on VM '$name'. Check $(vm_dir "$name")/serial.log" >&2
    exit 1
}

cmd_ssh() {
    local name="${1:-$DEFAULT_NAME}"
    shift || true
    if [[ "${1:-}" == "--" ]]; then
        shift
    fi
    # shellcheck disable=SC2046
    ssh $(ssh_opts) -p "$SSH_PORT" "${VM_USER}@127.0.0.1" "$@"
}

cmd_scp_to() {
    local name="$1"
    local src="$2"
    local dst="$3"
    # shellcheck disable=SC2046
    scp $(ssh_opts) -P "$SSH_PORT" "$src" "${VM_USER}@127.0.0.1:${dst}"
}

cmd_snapshot() {
    local name="$1"
    local snap="$2"
    local dir
    dir="$(vm_dir "$name")"
    if is_running "$name"; then
        echo "==> Creating live snapshot '$snap' on running VM '$name'..."
        monitor_cmd "$name" "savevm $snap"
    else
        echo "==> Creating offline snapshot '$snap' on stopped VM '$name'..."
        qemu-img snapshot -c "$snap" "$dir/disk.qcow2"
    fi
}

cmd_restore() {
    local name="$1"
    local snap="$2"
    local dir
    dir="$(vm_dir "$name")"
    if is_running "$name"; then
        echo "==> Restoring live snapshot '$snap' on running VM '$name'..."
        monitor_cmd "$name" "loadvm $snap"
    else
        echo "==> Restoring offline snapshot '$snap' on stopped VM '$name'..."
        qemu-img snapshot -a "$snap" "$dir/disk.qcow2"
    fi
}

cmd_stop() {
    local name="${1:-$DEFAULT_NAME}"
    local dir
    dir="$(vm_dir "$name")"
    if ! is_running "$name"; then
        echo "VM '$name' is not running."
        return 0
    fi
    local pid
    pid="$(cat "$dir/qemu.pid")"
    echo "==> Stopping VM '$name' (PID $pid)..."
    monitor_cmd "$name" "system_powerdown" >/dev/null 2>&1 || true
    for _ in $(seq 1 20); do
        if ! kill -0 "$pid" 2>/dev/null; then
            rm -f "$dir/qemu.pid"
            echo "==> VM '$name' stopped."
            return 0
        fi
        sleep 1
    done
    kill "$pid" 2>/dev/null || true
    rm -f "$dir/qemu.pid"
    echo "==> VM '$name' killed."
}

cmd_status() {
    local name="${1:-$DEFAULT_NAME}"
    local dir
    dir="$(vm_dir "$name")"
    if is_running "$name"; then
        echo "VM '$name': running (PID $(cat "$dir/qemu.pid"), SSH 127.0.0.1:${SSH_PORT})"
    elif [[ -f "$dir/disk.qcow2" ]]; then
        echo "VM '$name': stopped"
    else
        echo "VM '$name': not created"
    fi
    if [[ -f "$dir/disk.qcow2" ]]; then
        qemu-img snapshot -l "$dir/disk.qcow2" || true
    fi
}

sub="${1:-}"
shift || true
case "$sub" in
    create)   cmd_create "$@" ;;
    start)    cmd_start "$@" ;;
    wait-ssh) cmd_wait_ssh "$@" ;;
    ssh)      cmd_ssh "$@" ;;
    scp-to)   cmd_scp_to "$@" ;;
    snapshot) cmd_snapshot "$@" ;;
    restore)  cmd_restore "$@" ;;
    monitor)  monitor_cmd "$@" ;;
    stop)     cmd_stop "$@" ;;
    status)   cmd_status "$@" ;;
    *)
        echo "Usage: $0 {create|start|wait-ssh|ssh|scp-to|snapshot|restore|monitor|stop|status}" >&2
        exit 1
        ;;
esac
