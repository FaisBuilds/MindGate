#!/bin/bash
# MindGate watchdog. A second, independent unit that restarts mindgated if it
# is stopped or killed. mindgated in turn restarts this unit (self_watch.rs),
# so ending MindGate means taking down two independent units at once.
#
# A deliberate `systemctl stop` is honoured by systemd; this script is what
# turns it back on again, but only while a lock is running (`mg is-locked`).
# Outside a lock, stopping the service stays stopped.

DAEMON_UNIT="mindgated.service"
CHECK_INTERVAL=5

log() { logger -t mindgate-watchdog "$@"; }

log "watchdog starting; checking ${DAEMON_UNIT} every ${CHECK_INTERVAL}s"

while true; do
    if ! systemctl is-active --quiet "${DAEMON_UNIT}"; then
        # The lock lives in a root-readable file, so this works even while the
        # daemon is down. Exit status 0 means a lock is running.
        if /usr/bin/mg is-locked >/dev/null 2>&1; then
            log "${DAEMON_UNIT} is not active during a lock; restarting it"
            systemctl start "${DAEMON_UNIT}" || log "could not restart ${DAEMON_UNIT}"
        fi
    fi
    sleep "${CHECK_INTERVAL}"
done
