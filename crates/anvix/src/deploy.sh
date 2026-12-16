# Embedded Linux receiver. Runs with bash -c locally or over SSH. stdin is
# exclusively the tar stream built by Job::stream; never evaluate its contents.
set -euo pipefail
umask 022
base=$1 unit=$2 scope=$3 operation=$4 retain=$5 lines=$6 follow=$7
upload=false
if [[ $operation =~ ^[a-f0-9]{64}$ ]]; then upload=true; fi
fail() { echo "$unit: $*" >&2; exit 1; }
[[ $(uname -s) == Linux ]] || fail "expected Linux"
ctl=(systemctl)
if [[ $scope == user ]]; then
    ctl+=(--user)
    units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
else
    units=/etc/systemd/system
fi
link=$units/$unit
target=$base/current/$unit
control() { "${ctl[@]}" "$@" </dev/null; }
exists() { [[ -e $1 || -L $1 ]]; }
# Never adopt or overwrite a unit installed by another manager.
if exists "$link"; then
    [[ $(readlink "$link") == "$target" ]] || fail "unmanaged unit at $link"
else
    [[ $(control show --property=LoadState --value "$unit") == not-found ]] ||
        fail "unit already exists or systemd is unavailable"
fi
[[ $(realpath -m "$base") == "$base" ]] || fail "deployment path contains a symlink"
if $upload; then
    mkdir -p "$base" "$units"
fi
[[ -d $base && -O $base ]] || fail "expected an owned deployment directory"
cd "$base"
(( (8#$(stat -c %a .) & 0022) == 0 )) || fail "deployment directory must not be group/world writable"
exec 9<.
flock -n 9 || fail "another deployment is running"
if exists .anvix-owner; then
    [[ ! -L .anvix-owner && $(cat .anvix-owner) == "$scope/$unit" ]] || fail "directory belongs to another service"
else
    [[ $upload == true && -z $(ls -A) ]] || fail "expected an empty deployment directory"
    echo "$scope/$unit" >.anvix-owner
fi
[[ ! -L releases ]] || fail "unexpected releases symlink"
for pointer in current previous; do
    if exists "$pointer"; then
        [[ $(readlink "$pointer") =~ ^releases/[a-f0-9]{64}$ ]] || fail "invalid $pointer pointer"
    fi
done
old=$(readlink current || :)
# Never follow arbitrary directory entries when listing or pruning releases.
releases() {
    find releases -mindepth 1 -maxdepth 1 -type d -regextype posix-extended \
        -regex 'releases/[0-9a-f]{64}' -printf '%T@ %p\n' | LC_ALL=C sort -rn
}
case "$operation" in
    status|logs|start|stop|restart|history)
        [[ -n $old && -L $link ]] || fail "service is not deployed"
        case "$operation" in
            status)
                echo "current $old"
                control show --property=ActiveState,SubState,MainPID,Result,UnitFileState "$unit"
                ;;
            logs)
                exec 9<&-
                journal=(journalctl --no-pager --lines "$lines")
                if [[ $scope == user ]]; then
                    journal+=(--user-unit "$unit")
                else
                    journal+=(--unit "$unit")
                fi
                if [[ $follow == yes ]]; then journal+=(--follow); fi
                exec "${journal[@]}"
                ;;
            history)
                prior=$(readlink previous || :)
                releases | while read -r timestamp release; do
                    state=retained
                    if [[ $release == "$old" ]]; then state=current
                    elif [[ $release == "$prior" ]]; then state=previous; fi
                    printf '%s %s %s\n' "$(date -u -d "@$timestamp" +%FT%TZ)" "$state" "$release"
                done
                ;;
            *) control "$operation" "$unit" ;;
        esac
        exit 0
        ;;
esac
stage=$(mktemp -d .stage.XXXXXXXX)
changed=false
added=false
switch() {
    ln -sfn "$1" "$stage/pointer" && mv -Tf "$stage/pointer" "$2"
}
cleanup() {
    local status=$?
    trap - EXIT
    set +e
    if $changed; then
        echo "$unit: activation failed, restoring previous state" >&2
        if [[ -n $old ]]; then
            switch "$old" current && control daemon-reload && control restart "$unit" ||
                echo "$unit: rollback failed, inspect systemd logs" >&2
        else
            if $added; then
                control stop "$unit"
                rm -f "$link"
            fi
            rm -f current
            control daemon-reload
        fi
    fi
    rm -rf -- "$stage"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
digest() {
    (
        cd "$1" || exit 1
        [[ -z $(find . ! -type d ! -type f -print -quit) ]] || exit 1
        sha256sum app "$unit" || exit 1
        find . -type f ! -path ./app ! -path "./$unit" ! -path ./policy -printf '%P\0' |
            LC_ALL=C sort -z | xargs -0r sha256sum -- || exit 1
        sha256sum policy
    ) | sha256sum | cut -d' ' -f1
}
prune() {
    if ((retain == 0)); then return; fi
    local active prior keep stamp release
    active=$(readlink current)
    prior=$(readlink previous || :)
    keep=$((retain - 1))
    if [[ -n $prior && $prior != "$active" ]]; then keep=$((keep - 1)); fi
    releases | while read -r stamp release; do
        if [[ $release == "$active" || $release == "$prior" ]]; then continue; fi
        if ((keep > 0)); then keep=$((keep - 1)); continue; fi
        if [[ ! -L $release && releases/$(digest "$release") == "$release" ]]; then
            rm -rf -- "$release"
            echo "$unit pruned $release"
        fi
    done
}
if $upload; then
    mkdir -p releases
    next=releases/$operation
    if ! exists "$next"; then
        mkdir "$stage/files"
        echo anvix:upload
        tar --no-same-owner -xf - -C "$stage/files"
        find "$stage/files" -type d -exec chmod 755 {} +
        find "$stage/files" -type f -exec chmod 644 {} +
        chmod 755 "$stage/files/app"
        [[ $(digest "$stage/files") == "$operation" ]] || fail "upload checksum mismatch"
        mv -T "$stage/files" "$next"
    fi
else
    next=$(readlink previous) || fail "no previous release"
fi
[[ -d $next && ! -L $next && -x $next/app && releases/$(digest "$next") == "$next" ]] ||
    fail "invalid release $next"
read -r enable attempts url <"$next/policy"
if [[ $url != - ]]; then command -v curl >/dev/null || fail "HTTP checks require curl"; fi
healthy() {
    control is-active --quiet "$unit" || return 1
    if [[ $url != - ]]; then
        local status
        status=$(curl -qs --noproxy '*' --max-time 2 -o /dev/null -w '%{http_code}' "$url") || return 1
        [[ $status == 2?? ]]
    fi
}
if [[ $old == "$next" && -L $link ]] && healthy; then
    if [[ $enable == true ]] && ! control is-enabled --quiet "$unit"; then control enable "$unit"; fi
    prune
    echo "$unit unchanged $next"
    exit 0
fi
if ! exists "$link"; then
    ln -sT "$target" "$link"
    added=true
fi
[[ $(readlink "$link") == "$target" ]] || fail "unit changed during deployment"
changed=true
switch "$next" current
control daemon-reload
control restart "$unit"
for ((i=0; i<attempts; i++)); do
    if ((i>0)); then sleep 1; fi
    if healthy; then
        if [[ $enable == true ]]; then control enable "$unit"; fi
        if [[ -n $old && $old != "$next" ]]; then switch "$old" previous; fi
        changed=false
        touch "$next"
        if $upload; then prune; fi
        echo "$unit active $next"
        exit 0
    fi
done
fail "health check failed"
