'use strict';

// Inbound messages live only in this dialog. Do not merge them into the
// application snapshot, feeds, browser storage or any model prompt.
window.openInbox = function openInbox() {
  openSheet('社媒收件箱', '<div id="inbox-view"><p>正在读取本地记录…</p></div>', true);
  const view = sheet.querySelector('#inbox-view');
  const active = () => sheet.open && view.isConnected;
  let current = null, busy = false;
  function clear() {
    clearInterval(timer);
    current = null;
    view.replaceChildren();
    sheet.removeEventListener('close', clear);
  }
  sheet.addEventListener('close', clear);
  const timer = setInterval(() => {
    if (!active()) return clear();
    guard();
  }, 500);

  function guard() {
    const paused = snapshot?.paused || current?.paused || offline;
    const tip = view.querySelector('[data-inbox-warning]');
    if (tip) {
      tip.hidden = !paused;
      tip.textContent = offline ? '服务离线，暂时无法操作。' :
        '全局暂停中，只能查看已收消息。独立渠道桥的后台规则仍可能运行。恢复后请刷新。';
    }
    for (const el of view.querySelectorAll('button')) {
      el.disabled = busy || !!(paused && el.hasAttribute('data-write'));
    }
  }
  const button = (action, text, write = false, primary = false) =>
    `<button type="button" data-inbox="${action}" class="btn small${primary ? ' primary' : ''}" ${write ? 'data-write' : ''}>${text}</button>`;

  function summary(data) {
    if (!data) return '尚未同步';
    const changes = ['Telegram','Mastodon'].filter(p => data[p]).map(p => {
      const item = data[p];
      if (item.failed) return p + ' 同步失败';
      return p + ' 新增 ' + item.added + ' 条' +
        (item.answered ? '，已自动回复 ' + item.answered + ' 条' : '') +
        (item.unconfirmed ? '，待核实 ' + item.unconfirmed + ' 条' : '');
    });
    return [clock(data.at), ...changes].join(' · ');
  }
  function row(item, index) {
    const status = {sent: '已回复', unknown: '回执待核实，请勿重发', hidden: '已保护'}[item.reply_status];
    const action = item.reply_status === 'open' ? button('answer', '回复', true) :
      stamp(status || '不可回复', item.reply_status === 'sent' ? 'mint' : 'amber');
    return `<article data-row="${index}">
      <div class="split"><b>${esc(item.sender)}</b>${stamp(item.platform+' · '+item.kind, 'blue')}</div>
      <div class="work-text" style="max-height:12em;overflow:auto">${esc(item.text)}</div>
      <div class="toolbar"><time>${clock(item.sent_at)}</time>${action}</div>
    </article>`;
  }
  function render(message = '') {
    const {items, page, last_sync, interval, auto_reply} = current;
    const mode = interval ? '每 '+interval+' 秒后台同步' : '手动同步';
    view.innerHTML = `<div class="toolbar"><b>${mode}</b>
      <div class="actions">${button('refresh', '刷新记录')}${button('sync', '立即同步', true, true)}</div></div>
      <p>${esc(summary(last_sync))}</p>
      <p class="hint">${auto_reply ? 'Telegram 私信关键词回复已开启，同步时可能自动发出回复。' : '私信自动回复关闭。'}消息不交给模型。主机暂停无法停用独立渠道桥的后台规则。</p>
      <p class="warning" data-inbox-warning hidden></p>
      ${message ? '<p role="status">'+esc(message)+'</p>' : ''}
      ${items.length ? items.map(row).join('<div style="height:1px;margin:18px 0;background:#333c5a"></div>') :
        empty(page ? '没有更多消息。' : '暂无消息。可同步平台消息，或稍后刷新。')}
      <div class="actions">${page ? button('prev','上一页') : ''}<span class="sub">第 ${page+1} 页</span>
        ${items.length===50 && page<99999 ? button('next','下一页') : ''}</div>`;
    sheet.scrollTop = 0;
  }
  async function load(page, message) {
    const data = await request(page ? 'inbox/page/'+page : 'inbox');
    if (!active()) return;
    current = data;
    render(message);
  }
  async function locked(fn) {
    if (busy || !active()) return;
    busy = true;
    sheet.querySelector('.error').textContent = '';
    guard();
    try {
      await fn();
    } catch (error) {
      if (!active()) return;
      if (!current) view.innerHTML = button('refresh','重试');
      warn(error.message);
    } finally {
      busy = false;
      if (active()) guard();
    }
  }
  function compose(article, item) {
    if (item.reply_status !== 'open') return;
    const notice = item.platform === 'Mastodon' ? '仅提及原作者，署名和正文合计最多 500 字。' :
      item.kind === '讨论组' ? '回复会显示在原讨论组，组内成员均可看到。' : '回复将发送到原私聊。';
    const old = view.querySelector('form');
    if (old) {
      old.closest('article').querySelector('[data-inbox=answer]').style.display = '';
      old.remove();
    }
    article.querySelector('[data-inbox=answer]').style.display = 'none';
    const form = document.createElement('form');
    form.method = 'post';
    form.innerHTML = `<label class="field">回复内容<textarea rows="3" maxlength="500" required></textarea></label>
       <p>${notice}每条消息只能回复一次。</p>
       <div class="actions">${button('cancel','取消')}
       <button class="btn primary" type="submit" data-write>确认发送</button></div>`;
    form.onsubmit = event => {
      event.preventDefault();
      const text = form.querySelector('textarea').value.trim();
      if (!text) return warn('请填写回复内容。');
      if (offline || snapshot.paused || current.paused) return guard();
      locked(async () => {
        await request('inbox/'+encodeURIComponent(item.id)+'/reply', {text});
        if (!active()) return;
        item.reply_status = 'sent';
        article.outerHTML = row(item, current.items.indexOf(item));
        sheet.querySelector('.error').textContent = '';
      });
    };
    article.append(form);
    guard();
    form.querySelector('textarea').focus();
  }
  view.onclick = event => {
    const el = event.target.closest('button[data-inbox]');
    if (!el || el.disabled || busy) return;
    const action = el.dataset.inbox;
    const article = el.closest('article');
    if (action === 'answer') return compose(article, current.items[+article.dataset.row]);
    if (action === 'cancel') {
      article.querySelector('form').remove();
      article.querySelector('[data-inbox=answer]').style.display = '';
      return;
    }
    if (view.querySelector('textarea')?.value && !confirm('离开会丢弃未发送的回复，是否继续？')) return;
    locked(async () => {
      if (action === 'sync') {
        if (offline || snapshot.paused || current.paused) return;
        if (current.auto_reply && !confirm('同步可能触发已配置的 Telegram 私信自动回复。确认继续？')) return;
        const result = await request('inbox/sync', {});
        if (active()) await load(0, '同步结果　'+summary(result));
        return;
      }
      const page = current?.page || 0;
      await load(action === 'prev' ? page-1 : action === 'next' ? page+1 : page);
    });
  };
  locked(() => load(0));
};
