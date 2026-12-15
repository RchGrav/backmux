# tests/test_editor_pages.sh - the editor pages of the Record Manager
# (docs/editor-pages.md; console/mux_manager_form.c and mux_form_*.c): the
# process record page and the layout page, and backmux layout rename. The
# remote machine page is tested with the Remotes tab (test_link_manager.sh).
# Sourced by test_backmux.sh, which calls register_editor_pages_tests;
# wait_screen and wait_status come from test_remote.sh.

# A terminal (pgws) with the Record Manager open on the Running tab.
pages_workspace() {
  "$BACKMUX_TEST_BIN" detach --size 120 30 --name pgws -- "$BACKMUX_TEST_REAL_BIN" shell --name pgsh /bin/sh >/dev/null || return 1
  "$BACKMUX_TEST_BIN" wait pgws --match 'Records' --timeout 5000 >/dev/null || return 1
  "$BACKMUX_TEST_BIN" send pgws -k C-Space -k r || return 1
  wait_screen pgws 'Record Manager'
}

# The process record page: arguments shown and saved as a shell reads them,
# a field that fails its check marked, nothing saved until every field
# passes, Esc saves nothing, and the name saved last.
test_process_page() {
  "$BACKMUX_TEST_BIN" -dt --name pgcat -- sh -c 'echo PG-UP; exec cat' >/dev/null || return 1
  pages_workspace || return 1
  "$BACKMUX_TEST_BIN" send pgws / pgcat -k Enter e || return 1
  wait_screen pgws 'Edit process record: pgcat' || return 1
  wait_screen pgws "-c 'echo PG-UP; exec cat'" || return 1
  # Esc closes the page and saves nothing
  "$BACKMUX_TEST_BIN" send pgws -k C-u --text cancelled -k Escape || return 1
  wait_gone pgws 'Edit process record' || return 1
  if "$BACKMUX_TEST_BIN" info cancelled >/dev/null 2>&1; then echo "Esc saved the name" >&2; return 1; fi
  # a folder that does not exist is marked, and Enter saves nothing
  "$BACKMUX_TEST_BIN" send pgws e || return 1
  wait_screen pgws 'Edit process record: pgcat' || return 1
  "$BACKMUX_TEST_BIN" send pgws -k Down -k Down -k Down -k Down --text nosuch-folder-pg -k Enter || return 1
  wait_screen pgws '! not a folder:' || return 1
  wait_screen pgws 'Not saved: correct the fields marked !.' || return 1
  # an unclosed quote is marked until it is closed
  "$BACKMUX_TEST_BIN" send pgws -k C-u -k Up -k C-u --text "-c 'echo \"PG two words\"; exec cat" || return 1
  wait_screen pgws '! a quote is not closed' || return 1
  "$BACKMUX_TEST_BIN" send pgws --text "'" -k Up -k Up -k Up -k C-u --text pgx -k Enter || return 1
  wait_screen pgws 'Saved the launch settings.' || return 1
  "$BACKMUX_TEST_BIN" info pgx >/dev/null 2>&1 || { echo "the name was not saved" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" info pgx | grep -q 'nosuch-folder-pg'; then echo "a refused folder was saved" >&2; return 1; fi
  # the quoted words are one argument: the next launch prints them
  "$BACKMUX_TEST_BIN" end pgx >/dev/null 2>&1 || true
  wait_status pgx 'Exited' || return 1
  "$BACKMUX_TEST_BIN" recall pgx >/dev/null 2>&1 || return 1
  wait_screen pgx 'PG two words' || return 1
  "$BACKMUX_TEST_BIN" end pgx pgws >/dev/null 2>&1 || true
}

# backmux layout rename moves the file, and the zone that loads it at
# start moves with it; a name another layout has is refused. The layout
# page renames a layout, marks a name another layout has, shows the zone
# that loads it at start, and lists its panes.
test_layout_page() {
  local d="$HOME/.config/backmux/layouts"
  mkdir -p "$d" || return 1
  printf '# Backmux layout 7\nview 0 0\npane 1A lpa\npane 1B lpb\n' >"$d/lr1" || return 1
  printf '# Backmux layout 7\nview 0 0\npane 1A lpc\n' >"$d/lr2" && actor_chown "$HOME/.config" || return 1
  pages_workspace || return 1
  "$BACKMUX_TEST_BIN" layout load lr1 >/dev/null 2>&1 || return 1
  out_has ' - *lr1$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" layout default lr1 1 || return 1
  "$BACKMUX_TEST_BIN" layout rename lr1 lr3 2>"$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  grep -q '^Renamed layout lr1 to lr3\.$' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  [ -e "$d/lr3" ] && [ ! -e "$d/lr1" ] || { echo "the layout file did not move" >&2; ls "$d" >&2; return 1; }
  out_has 'zone 1 *lr3$' "$BACKMUX_TEST_BIN" layout list || { echo "the zone did not move with the name" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  if "$BACKMUX_TEST_BIN" layout rename lr3 lr2 2>"$TEST_ROOT/err"; then echo "a taken name was given" >&2; return 1; fi
  grep -q 'another layout is named lr2' "$TEST_ROOT/err" || { cat "$TEST_ROOT/err" >&2; return 1; }
  if "$BACKMUX_TEST_BIN" layout rename nosuch lr9 2>/dev/null; then echo "a missing layout was renamed" >&2; return 1; fi
  # the page: the fourth tab, the layout found with the filter
  "$BACKMUX_TEST_BIN" send pgws -k S-Tab -k S-Tab || return 1
  wait_screen pgws 'Load here' || return 1
  "$BACKMUX_TEST_BIN" send pgws / lr3 -k Enter e || return 1
  wait_screen pgws 'Edit layout: lr3' || return 1
  wait_screen pgws '1A lpa, 1B lpb' || return 1
  wait_screen pgws 'Zone 1' || return 1
  "$BACKMUX_TEST_BIN" send pgws -k C-u --text lr2 || return 1
  wait_screen pgws '! another layout has this name' || return 1
  # The layout directory stays writable while the settings directory refuses updates.
  if [ "$TEST_UID" != 0 ]; then
    chmod u-w "$HOME/.config/backmux" || return 1
    local failed=0
    "$BACKMUX_TEST_BIN" send pgws -k C-u --text lrn -k Enter &&
      wait_screen pgws 'Startup update failed. Press Enter to retry.' || failed=1
    chmod u+w "$HOME/.config/backmux" || return 1
    [ "$failed" = 0 ] && [ -e "$d/lrn" ] && [ ! -e "$d/lr3" ] || return 1
    "$BACKMUX_TEST_BIN" send pgws -k Enter || return 1
  else
    "$BACKMUX_TEST_BIN" send pgws -k C-u --text lrn -k Enter || return 1
  fi
  wait_screen pgws 'Saved layout lrn.' || return 1
  wait_screen pgws 'filter lrn' || return 1
  wait_screen pgws 'Clear default' || return 1
  [ -e "$d/lrn" ] && [ ! -e "$d/lr3" ] || { echo "the page did not rename the layout" >&2; ls "$d" >&2; return 1; }
  out_has 'zone 1 *lrn$' "$BACKMUX_TEST_BIN" layout list || { echo "the zone did not move with the page's rename" >&2; "$BACKMUX_TEST_BIN" layout list >&2; return 1; }
  "$BACKMUX_TEST_BIN" send pgws -k Escape || return 1
  wait_gone pgws 'filter lrn' || return 1
  "$BACKMUX_TEST_BIN" send pgws / lrn -k Enter || return 1
  wait_screen pgws 'Clear default' || return 1
  "$BACKMUX_TEST_BIN" send pgws a || return 1
  wait_screen pgws 'Startup default' || return 1
  "$BACKMUX_TEST_BIN" send pgws -k Escape || return 1
  wait_screen pgws 'Clear default' || return 1
  "$BACKMUX_TEST_BIN" send pgws a -k Enter || return 1
  wait_screen pgws 'Set default' || return 1
  out_has ' - *lrn$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" send pgws a --text ' ' -k Enter || return 1
  wait_screen pgws 'default for zone 2' || return 1
  out_has 'zone 2 *lrn$' "$BACKMUX_TEST_BIN" layout list || return 1
  "$BACKMUX_TEST_BIN" end pgws >/dev/null 2>&1 || true
}

register_editor_pages_tests() {
  run_test "the process record page: arguments as a shell reads them, a failing field marked and nothing saved, Esc saves nothing, the name saved last" test_process_page
  run_test "layout rename moves the file and the zone that loads it; the layout page renames a layout, shows that zone and lists its panes" test_layout_page
}
