# Guardrail #13: the logic behind hook-bypass-guard.sh. POSIX awk (mawk on
# Linux, gawk in Git for Windows), no extensions.
#
# Reads the PreToolUse JSON, takes the Bash command out of it, and splits the
# command into simple commands the way a shell would (quotes, `;`, `&&`, `|`,
# subshells, heredocs). Only the arguments of a command that *is* git are
# checked, so text that merely mentions a flag (a commit message, a heredoc
# body, a grep pattern) is never blocked. Blocked:
#   - `--no-verify` on any git subcommand, and `git commit -n`
#   - setting the hooks path: `git -c core.hooksPath=…`, or `git config`
#     with core.hooksPath and a value, `--unset`, `--add` and the like.
#     Reading it (`git config core.hooksPath`, `--get`) is allowed.
# The scripts of `bash -c`, `sh -c` and `eval`, and heredocs fed to a shell,
# are checked as commands too.
#
# Prints the reason and exits 2 to block; exits 0 to allow.

BEGIN {
    RS = "\001"
    blocked = ""
}

{ json = json $0 "\n" }

END {
    cmd = json_command(json)
    if (cmd != "") check_text(cmd)
    if (blocked != "") {
        print "Blocked: " blocked ". Git hooks are guardrails (docs/dev/GUARDRAILS.md). Fix the failing check instead of bypassing it; ask the user if you think a bypass is warranted." > "/dev/stderr"
        exit 2
    }
    exit 0
}

# The decoded value of the first "command" key, or "" if there's none.
function json_command(s,    i, n, k, c, e, out) {
    i = index(s, "\"command\"")
    if (i == 0) return ""
    s = substr(s, i + 9)
    if (!match(s, /^[ \t\r\n]*:[ \t\r\n]*"/)) return ""
    s = substr(s, RLENGTH + 1)
    n = length(s)
    out = ""
    for (k = 1; k <= n; k++) {
        c = substr(s, k, 1)
        if (c == "\\") {
            k++
            e = substr(s, k, 1)
            if (e == "n") out = out "\n"
            else if (e == "t") out = out "\t"
            else if (e == "r" || e == "b" || e == "f") out = out " "
            else if (e == "u") { out = out "?"; k += 4 }
            else out = out e
        } else if (c == "\"") {
            break
        } else {
            out = out c
        }
    }
    return out
}

# Checks a whole script: line by line, with continuations joined and
# heredoc bodies taken out (and checked only when a shell reads them).
function check_text(text,    lines, n, i, line, body, d, dn, delims, strip, inspect, j) {
    gsub(/\\\n/, "", text)
    n = split(text, lines, "\n")
    i = 1
    while (i <= n) {
        line = lines[i]
        i++
        # check_line fills HD_DELIM / HD_STRIP / HD_COUNT and HD_SHELL.
        check_line(line)
        dn = HD_COUNT
        for (d = 1; d <= dn; d++) {
            delims[d] = HD_DELIM[d]
            strip[d] = HD_STRIP[d]
        }
        inspect = HD_SHELL
        for (d = 1; d <= dn; d++) {
            body = ""
            while (i <= n) {
                j = lines[i]
                i++
                if (strip[d]) sub(/^\t+/, "", j)
                if (j == delims[d]) break
                body = body j "\n"
            }
            if (inspect) check_text(body)
        }
    }
}

# Splits one line into simple commands and checks each. Leaves the line's
# heredoc delimiters in HD_DELIM (with HD_STRIP for `<<-`) and sets HD_SHELL
# when a shell reads them as a script.
function check_line(line,    n, k, c, nx, q, word, inword, words, nw, hd, m, delim, hdd, hds, hdn, shell, d) {
    # Locals until the end: a nested script (`bash -c`) runs check_line too.
    hdn = 0
    shell = 0
    n = length(line)
    q = ""
    word = ""
    inword = 0
    nw = 0
    hd = 0
    for (k = 1; k <= n; k++) {
        c = substr(line, k, 1)
        nx = substr(line, k + 1, 1)
        if (q == "'") {
            if (c == "'") q = ""; else word = word c
            continue
        }
        if (q == "\"") {
            if (c == "\\" && (nx == "\"" || nx == "\\" || nx == "$" || nx == "`")) { word = word nx; k++ }
            else if (c == "\"") q = ""
            else word = word c
            continue
        }
        if (c == "'" || c == "\"") { q = c; inword = 1; continue }
        if (c == "\\") { word = word nx; inword = 1; k++; continue }
        if (c == "#" && !inword) break
        if (c == "$" && nx == "{") {
            # ${VAR}: one word, braces and all.
            while (k <= n && substr(line, k, 1) != "}") { word = word substr(line, k, 1); k++ }
            word = word "}"
            inword = 1
            continue
        }
        if (c == "<" && nx == "<" && substr(line, k + 2, 1) == "<") {
            # A here-string, not a heredoc.
            word = word "<<<"
            inword = 1
            k += 2
            continue
        }
        if (c == "&" && (substr(line, k - 1, 1) == ">" || substr(line, k - 1, 1) == "<")) {
            # 2>&1: a redirection, not a separator.
            word = word c
            inword = 1
            continue
        }
        if (c == "<" && nx == "<") {
            # A heredoc: remember its delimiter, which ends the redirection.
            if (inword) { nw++; words[nw] = word; word = ""; inword = 0 }
            k += 2
            m = 0
            if (substr(line, k, 1) == "-") { m = 1; k++ }
            while (substr(line, k, 1) == " " || substr(line, k, 1) == "\t") k++
            delim = ""
            while (k <= n) {
                c = substr(line, k, 1)
                if (c == " " || c == "\t" || c == ";" || c == "|" || c == "&" || c == ")" || c == "<" || c == ">") break
                if (c != "'" && c != "\"" && c != "\\") delim = delim c
                k++
            }
            k--
            hdn++
            hdd[hdn] = delim
            hds[hdn] = m
            hd = 1
            continue
        }
        if (c == ";" || c == "|" || c == "&" || c == "(" || c == ")" || c == "`" || ((c == "{" || c == "}") && !inword) || (c == "$" && nx == "(")) {
            if (inword) { nw++; words[nw] = word; word = ""; inword = 0 }
            if (check_words(words, nw, hd)) shell = 1
            nw = 0
            hd = 0
            continue
        }
        if (c == " " || c == "\t" || c == "\r") {
            if (inword) { nw++; words[nw] = word; word = ""; inword = 0 }
            continue
        }
        word = word c
        inword = 1
    }
    if (inword) { nw++; words[nw] = word }
    if (check_words(words, nw, hd)) shell = 1
    HD_COUNT = hdn
    for (d = 1; d <= hdn; d++) {
        HD_DELIM[d] = hdd[d]
        HD_STRIP[d] = hds[d]
    }
    HD_SHELL = shell
}

function block(reason) {
    if (blocked == "") blocked = reason
}

function basename(p) {
    sub(/.*[\/\\]/, "", p)
    sub(/\.exe$/, "", p)
    return p
}

# Checks one simple command. Returns 1 when it's a shell that reads a
# heredoc on this line as its script.
function check_words(w, nw, has_heredoc,    j, prog, k, script, rest) {
    j = 1
    while (j <= nw && (w[j] ~ /^[A-Za-z_][A-Za-z0-9_]*=/ || w[j] ~ /^(command|exec|env|sudo|nohup|time|builtin|then|do|else|elif|if|while|until|!)$/)) j++
    if (j > nw) return 0
    prog = basename(w[j])
    if (prog == "bash" || prog == "sh" || prog == "zsh" || prog == "dash") {
        for (k = j + 1; k <= nw; k++) {
            if (w[k] ~ /^-[A-Za-z]*c[A-Za-z]*$/ && k + 1 <= nw) {
                check_text(w[k + 1])
                return 0
            }
        }
        return has_heredoc
    }
    if (prog == "eval") {
        rest = ""
        for (k = j + 1; k <= nw; k++) rest = rest " " w[k]
        check_text(rest)
        return 0
    }
    if (prog == "git") check_git(w, j, nw)
    return 0
}

function is_hooks_path(s) {
    return tolower(s) ~ /^core\.hookspath(=|$)/
}

# `w[j]` is git: its global options, then the subcommand's arguments.
function check_git(w, j, nw,    k, sub_, a) {
    k = j + 1
    while (k <= nw && w[k] ~ /^-/) {
        if (w[k] == "-c" || w[k] == "--config-env") {
            if (is_hooks_path(w[k + 1])) block("git -c " w[k + 1] " overrides the hooks path")
            k += 2
        } else if (w[k] ~ /^-c./ || w[k] ~ /^--config-env=/) {
            a = w[k]
            sub(/^(-c|--config-env=)/, "", a)
            if (is_hooks_path(a)) block("git -c " a " overrides the hooks path")
            k++
        } else if (w[k] == "-C" || w[k] == "--git-dir" || w[k] == "--work-tree" || w[k] == "--namespace") {
            k += 2
        } else {
            k++
        }
    }
    if (k > nw) return
    sub_ = w[k]
    for (a = k + 1; a <= nw; a++) {
        if (w[a] == "--no-verify") block("git " sub_ " --no-verify skips the hooks")
    }
    if (sub_ == "commit") check_commit(w, k, nw)
    if (sub_ == "config") check_config(w, k, nw)
}

# `git commit -n` (alone or in a cluster such as `-an`) skips the hooks.
function check_commit(w, k, nw,    a, i, letter, flags) {
    for (a = k + 1; a <= nw; a++) {
        if (w[a] ~ /^(-m|-F|-c|-C|-t|--message|--file|--author|--date|--fixup|--squash|--template|--cleanup|--trailer|--reuse-message|--reedit-message)$/) {
            a++
            continue
        }
        if (w[a] == "--") return
        if (w[a] !~ /^-[A-Za-z]+$/) continue
        flags = substr(w[a], 2)
        for (i = 1; i <= length(flags); i++) {
            letter = substr(flags, i, 1)
            if (letter == "n") { block("git commit -n skips the hooks"); return }
            # These take a value: the rest of the cluster is that value.
            if (index("mFcCtS", letter)) break
        }
    }
}

# `git config` may read core.hooksPath, not change it.
function check_config(w, k, nw,    a, has_key, positional, writes) {
    has_key = 0
    positional = 0
    writes = 0
    for (a = k + 1; a <= nw; a++) {
        if (w[a] ~ /^(--file|-f|--blob|--type|--default|--comment|--value|--fixed-value-of)$/) { a++; continue }
        if (w[a] ~ /^(--unset|--unset-all|--replace-all|--add|--rename-section|--remove-section|--edit|-e)$/) { writes = 1; continue }
        if (w[a] ~ /^-/) continue
        if (positional == 0 && w[a] ~ /^(set|unset|rename-section|remove-section|edit)$/) { writes = 1; continue }
        if (positional == 0 && w[a] ~ /^(get|list)$/) continue
        if (is_hooks_path(w[a])) has_key = 1
        positional++
    }
    if (has_key && (writes || positional > 1)) block("git config changes core.hooksPath")
}
