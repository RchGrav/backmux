/* Backmux patch. Rewrap primary-screen text on cell boundaries. Only
 * cells displaced by resizing can return when the viewport grows. */
#define REFLOW_BREAK (UINT32_MAX - 1)
#define REFLOW_LIMIT (1000 * 1001)

/* An input editor can scroll the screen as it repaints a longer prompt.
 * Keep the displaced rows connected until the visible screen turns over.
 * This buffer is only allocated when a resize has hidden content. */
static void retain_scrolled_row(VTermScreen *screen)
{
  int wraps = screen->state->lineinfo[0].continuation;
  int len = line_popcount(screen->buffer, 0, screen->rows, screen->cols);
  int need = screen->prefix_len + len + !wraps;
  if(screen->prefix_budget-- <= 0 || need > REFLOW_LIMIT) {
    discard_prefix(screen);
    return;
  }
  if(need > screen->prefix_cap) {
    int cap = need + 4 * screen->cols;
    if(cap > REFLOW_LIMIT) cap = REFLOW_LIMIT;
    ScreenCell *buf = vterm_allocator_malloc(screen->vt, sizeof(*buf) * cap);
    if(screen->prefix) {
      memcpy(buf, screen->prefix, sizeof(*buf) * screen->prefix_len);
      vterm_allocator_free(screen->vt, screen->prefix);
    }
    screen->prefix = buf;
    screen->prefix_cap = cap;
  }
  if(len) memcpy(screen->prefix + screen->prefix_len, screen->buffer, sizeof(*screen->prefix) * len);
  if(!wraps) screen->prefix[need - 1] = (ScreenCell){ .ch = REFLOW_BREAK };
  screen->prefix_len = need;
}

/* The editor repaints the entire input, including any part that had
 * scrolled above row zero. Keep completed lines above that input. */
void vterm_screen_begin_redraw(VTermScreen *screen)
{
  if(!screen->prefix) screen->prefix_budget = 1;
  if(!screen->state->lineinfo[0].continuation) return;
  int row = screen->state->pos.row;
  while(row > 0 && screen->state->lineinfo[row].continuation) row--;
  if(row) return;
  while(screen->prefix_len && screen->prefix[screen->prefix_len - 1].ch != REFLOW_BREAK)
    screen->prefix_len--;
  screen->state->lineinfo[0].continuation = 0;
}

static void reflow_primary(VTermScreen *screen, int rows, int cols,
                           int active, VTermStateFields *fields)
{
  VTerm *vt = screen->vt;
  VTermLineInfo *lines = fields->lineinfos[0];
  ScreenCell *old = screen->buffers[0];
  VTermPos cursor = active ? fields->pos : screen->state->saved.pos;
  if(cursor.row >= screen->rows) cursor.row = screen->rows - 1;
  if(cursor.col >= screen->cols) cursor.col = screen->cols - 1;

  /* Readline erases as many physical input rows as it drew before
   * SIGWINCH. Remember that distance until its first redraw. */
  int first = cursor.row;
  while(first > 0 && lines[first].continuation) first--;
  int editor = active && screen->state->mode.bracketpaste;
  int offset = cursor.row - first;
  int pending = screen->state->redraw_rows;
  if(pending)
    offset = pending - 1;
  else if(editor && lines[first].continuation) {
    int n = screen->prefix_len;
    while(n && screen->prefix[n-1].ch != REFLOW_BREAK) n--;
    offset += (screen->prefix_len - n + screen->cols - 1) / screen->cols;
  }
  screen->state->redraw_rows = 0;
  screen->state->editor_edge = EDGE_NONE;
  screen->state->redraw_cr = 0;

  /* Flatten soft wraps. A hard break occupies one slot, including for
   * an empty line. An erased cell before a wide wrap is padding. */
  int n = screen->prefix_len;
  int capacity = n + screen->rows * (screen->cols + 1);
  ScreenCell *text = vterm_allocator_malloc(vt, sizeof(*text) * capacity);
  if(n) memcpy(text, screen->prefix, sizeof(*text) * n);
  int caret = 0;
  int used = n;
  for(int y = 0; y < screen->rows; y++) {
    ScreenCell *src = old + y * screen->cols;
    int wraps = y + 1 < screen->rows && lines[y + 1].continuation;
    int len = line_popcount(old, y, screen->rows, screen->cols);
    if(wraps && editor && y >= first && y < cursor.row) {
      /* Readline counts the explicit advance immediately following a
       * wrap as part of the same row. Leave erased padding out of input. */
      if(!pending && len == 1 && lines[y].continuation && screen->cols > 2)
        offset--;
    }
    else if(wraps) {
      len = screen->cols;
      if(len > 1 && !src[len-1].ch && src[len+1].ch == UINT32_MAX)
        len--;
    }
    if(y == cursor.row) {
      if(len < cursor.col) len = cursor.col;
      caret = n + cursor.col;
      if(active && screen->state->at_phantom) caret = n + len;
    }
    memcpy(text + n, src, sizeof(*src) * len);
    n += len;
    if(!wraps) text[n++].ch = REFLOW_BREAK;
    if(len || wraps || y <= cursor.row) used = n;
  }

  /* Keep the start of each visual row. A double-width glyph moves as
   * a pair, even when only one cell remains at the right edge. */
  int *starts = vterm_allocator_malloc(vt, sizeof(*starts) * (used + 1));
  int count = 0, caret_row = 0, caret_col = 0;
  for(int i = 0; i < used;) {
    int start = starts[count] = i;
    while(i < used && text[i].ch != REFLOW_BREAK) {
      int width = i + 1 < used && text[i+1].ch == UINT32_MAX ? 2 : 1;
      if(i != start && i - start + width > cols) break;
      i += width;
    }
    if(i < used && text[i].ch == REFLOW_BREAK) i++;
    if(start <= caret && caret < i) {
      caret_row = count;
      caret_col = caret - start;
    }
    count++;
  }
  starts[count] = used;
  int top = count > rows ? count - rows : 0;
  int clipped = 0;
  if(top > caret_row) top = caret_row;
  if(editor) {
    int start = caret_row;
    while(start > 0 && text[starts[start]-1].ch != REFLOW_BREAK) start--;
    /* Keep the first input row visible when the old layout was taller
     * than this pane. Cursor-up commands stop at the top margin. */
    int repaint = start + (offset < rows ? offset : rows - 1);
    if(repaint >= top + rows) top = repaint - rows + 1;
    if(top > start) clipped = top - start;
    screen->state->redraw_row = repaint - top + clipped;
    screen->state->redraw_rows = offset + 1;
  }
  int hidden = starts[top];
  if(hidden > REFLOW_LIMIT) hidden = REFLOW_LIMIT;
  discard_prefix(screen);
  if(hidden) {
    screen->prefix = vterm_allocator_malloc(vt, sizeof(*text) * hidden);
    memcpy(screen->prefix, text + starts[top] - hidden, sizeof(*text) * hidden);
    screen->prefix_len = screen->prefix_cap = hidden;
    screen->prefix_budget = rows + clipped;
  }

  ScreenCell *out = alloc_buffer(screen, rows, cols);
  VTermLineInfo *info = vterm_allocator_malloc(vt, sizeof(*info) * rows);
  for(int y = 0; y < rows && y + top < count; y++) {
    int start = starts[y + top], end = starts[y + top + 1];
    if(text[end-1].ch == REFLOW_BREAK) end--;
    if(end - start <= cols)
      memcpy(out + y * cols, text + start, (end - start) * sizeof(*out));
    info[y].continuation = start && text[start-1].ch != REFLOW_BREAK;
    info[y].doublewidth = out[y * cols].pen.dwl;
    info[y].doubleheight = out[y * cols].pen.dhl;
  }

  cursor.row = caret_row - top;
  cursor.col = caret_col < cols ? caret_col : cols - 1;
  if(active) {
    fields->pos = cursor;
    screen->state->at_phantom = caret_col >= cols;
  }
  else screen->state->saved.pos = cursor;
  screen->buffers[0] = out;
  fields->lineinfos[0] = info;
  vterm_allocator_free(vt, old);
  vterm_allocator_free(vt, lines);
  vterm_allocator_free(vt, starts);
  vterm_allocator_free(vt, text);
}
