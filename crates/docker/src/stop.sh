# Ends the processes of one run in a container: sh -c SCRIPT sh TOKEN CODE. CODE is the exit code
# when there is no such process. It needs nothing but a POSIX sh, sleep and /proc.
#
# The program was started with the variable NERUVIK_RUN_TOKEN, which its children inherit, also in
# another session and when their parent is gone. Children count too, and members of a session that
# one of these processes leads: another user's variables cannot be read, and a program can
# overwrite its own. A session that something else leads is never taken as a whole.
#
# A process is written as pid:start, because a pid can be used again.
mark="NERUVIK_RUN_$1=";
none=$2;
known=" ";
sessions=" ";
other=" ";
asked=" ";
begin=;

now() {
  read -r up rest </proc/uptime;
  up=${up%%.*};
};

marked() {
  while IFS= read -r line || [ -n "$line" ]; do
    case $line in *"$mark"*) return 0;; esac;
  done 2>/dev/null <"/proc/$1/environ";
  return 1;
};

look() {
  all=;
  alive=;
  for dir in /proc/[0-9]*; do
    pid=${dir#/proc/};
    [ "$pid" != 1 ] && [ "$pid" != "$$" ] || continue;
    stat=;
    { IFS= read -r stat <"$dir/stat"; } 2>/dev/null;
    [ -n "$stat" ] || continue;
    set -- ${stat##*) };
    case $1 in [ZXx]) continue;; esac;
    it="$pid:${20}";
    all="$all $it/$2/$4";
    case $known$other in *" $it "*) continue;; esac;
    if marked "$pid"; then
      known="$known$it ";
      [ "$4" != "$pid" ] || sessions="$sessions$4 ";
    elif [ -n "$begin" ]; then
      other="$other$it ";
    fi;
  done;
  more=1;
  while [ -n "$more" ]; do
    more=;
    for entry in $all; do
      it=${entry%%/*};
      case $known in *" $it "*) continue;; esac;
      from=${entry#*/};
      session=${from#*/};
      from=${from%/*};
      case $sessions in *" $session "*) from=;; esac;
      case $known in *" $from:"*) from=;; esac;
      [ -z "$from" ] || continue;
      known="$known$it ";
      [ "$session" != "${it%:*}" ] || sessions="$sessions$session ";
      more=1;
    done;
  done;
  for entry in $all; do
    it=${entry%%/*};
    case $known in *" $it "*) alive="$alive $it";; esac;
  done;
};

now;
[ -n "$up" ] || exit 1;
start=$up;
while :; do
  look;
  now;
  if [ -z "$alive" ]; then
    [ -z "$begin" ] || exit 0;
    [ $((up - start)) -lt 2 ] || exit "$none";
  else
    [ -n "$begin" ] || begin=$up;
    [ $((up - begin)) -lt 5 ] || exit 1;
    for it in $alive; do
      pid=${it%:*};
      if [ $((up - begin)) -ge 3 ]; then
        kill -s KILL "$pid" 2>/dev/null;
      else
        case $asked in *" $it "*) continue;; esac;
        asked="$asked$it ";
        kill -s TERM "$pid" 2>/dev/null;
      fi;
    done;
  fi;
  sleep 0.1 2>/dev/null || sleep 1 2>/dev/null;
done
