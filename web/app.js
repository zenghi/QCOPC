'use strict';

// All strings crossing the API boundary are escaped, including those from models.
const $ = selector => document.querySelector(selector);
const app = $('#app');
const sheet = $('#sheet');
const esc = value => String(value ?? '').replace(/[&<>"']/g,
  c => ({'&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;'}[c]));
const fmt = n => Number(n).toLocaleString('zh-CN', {maximumFractionDigits:2});
const money = n => '¥' + fmt(n/100);
const cents = n => Math.round(Number(n) * 100);
const clock = (seconds, date = true) => {
  if (!seconds) return '待执行';
  const d = new Date(seconds * 1000);
  const pad = n => String(n).padStart(2, '0');
  return (date ? pad(d.getMonth()+1)+'/'+pad(d.getDate())+' ' : '') + pad(d.getHours()) + ':' + pad(d.getMinutes());
};
const uid = () => Array.from(crypto.getRandomValues(new Uint32Array(4)), n=>n.toString(16).padStart(8,'0')).join('');
const glyph = {
  erp:'M2 20V9l10-6 10 6v11H2ZM7 20V10h10v10M7 14h10M7 17h10',
  home:'M15.2 12A3.2 3.2 0 1 1 8.8 12a3.2 3.2 0 1 1 6.4 0ZM21.5 14Q22 18 17 18Q10 18 4 12Q-1 6 5 5Q12 4 19 10M10 3Q15 0 15 7Q15 14 10 20Q5 25 5 18M21 6a2 2 0 1 1-4 0a2 2 0 1 1 4 0Z',
  desk:'M6 5H4v16h16V5h-2M8 3h8v4H8ZM8 12h8M8 16h5',
  agent:'m2 7 10-5 10 5-10 5-10-5Zm0 5 10 5 10-5M2 17l10 5 10-5',
  rules:'M3 6h4m5 0h9M3 18h9m5 0h4M7 6a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0ZM12 18a2.5 2.5 0 1 0 5 0 2.5 2.5 0 1 0-5 0Z',
  media:'M4 8h6l9-5v18l-9-5H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2ZM6 16l2 5h3l-1-5M22 10v4',
  sales:'M2 3h3l3 13h11l3-10H6M11 20a1.3 1.3 0 1 1-2.6 0 1.3 1.3 0 0 1 2.6 0Zm9 0a1.3 1.3 0 1 1-2.6 0 1.3 1.3 0 0 1 2.6 0Z',
  history:'M3 21v-8h4v8H3Zm7 0V7h4v14h-4Zm7 0V3h4v18h-4Z',
  devices:'M6 19A4.5 4.5 0 1 1 6 10 7 7 0 0 1 19.8 12 3.7 3.7 0 0 1 18 19H6Z',
  bell:'M4 16q2-2 2-6Q6 4 12 4t6 6q0 4 2 6v1H4zM10 20q2 2 4 0',
  right:'m9 6 6 6-6 6', down:'m6 9 6 6 6-6', plus:'M4 12h16M12 4v16', close:'M5 5l14 14M19 5 5 19', arrow:'M3 12h18m-6-6 6 6-6 6',
  pause:'M8 5v14M16 5v14', play:'M6 4v16l14-8Z', more:'M4 12h.5M12 12h.5M20 12h.5',
  warning:'m12 3 10 18H2ZM12 9v5m0 3v.3', tick:'m5 12 5 5L20 6', trend:'M2 18 9 10l5 4 8-10m-7 0h7v7',
  box:'m3 7 9-5 9 5-9 5-9-5Zm0 0v10l9 5 9-5V7M12 12v10M8 4l9 5',
  file:'M5 2h9l5 5v15H5zM14 2v6h5M9 12h6M9 16h5',
  shield:'M12 2 4 5v7q0 6 8 10 8-4 8-10V5ZM8.5 11.5l2.5 2.5 5-5',
  power:'m13 2-10 12h8l-1 8 11-13h-9Z',
  wallet:'M5 7h15v13H5q-2 0-2-2V6q0-2 2-2h12v3m3 4h-6v5h6Z',
  clock:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 7v5l4 2',
  download:'M12 3v12m-6-6 6 6 6-6M3 16v5h18v-5', copy:'M8 8h13v13H8ZM4 16H3V3h13v1',
  computer:'M2 4h20v14H2ZM12 18v3M7 21h10', graph:'M2 13h5l3-10 4 18 3-8h5',
  logout:'M10 4H3v16h7m-1-8h12m-5-5 5 5-5 5',
  target:'M20 10a8.5 8.5 0 1 1-6-6M16 13a4 4 0 1 1-5-5M12 12l9-9M17 3h4v4'
};
const icon = (name, size=20) => `<svg width="${size}" height="${size}" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${name==='more'?3.4:1.75}" stroke-linecap="round" stroke-linejoin="round"><path d="${glyph[name]}"/></svg>`;
const logo = '<span class="logo"><svg width="36" height="36" viewBox="0 0 36 36" aria-hidden="true"><path fill="#c5d1ff" d="M5 9h7l8 9-8 9H5l8-9z"/><path d="M15 9h7l8 9-8 9h-7l8-9z" fill="white"/></svg></span><b>QCOPC</b>';
const pages = {home:'自动经营',agent:'Agent 调度',desk:'通用委派',rules:'经营规则',media:'宣发与获客',sales:'销售与履约',erp:'工厂与仓储',history:'经营复盘',devices:'设备与云'};
const statuses = {
  queued:['等待派工','quiet'], running:['执行中','blue'], review:['质检中','blue'], scheduled:['已排期','blue'],
  publishing:['发布中','blue'], ready:['已验收','mint'], done:['已完成','mint'], published:['已发布','mint'],
  blocked:['待处理','amber'], unknown:['待核实回执','amber']
};
const stamp = (text, tone='quiet') => `<span class="stamp ${tone}">${esc(text)}</span>`;
// The host grants read-only recovery via receipt_check.status. Never
// suppress a normal channel, an expired wait or a contradictory grant.
const hostTime=Symbol('hostTime');
let automaticChecks=new Set();
function scheduledChecks(state){
  const ids=new Set(), channel='模拟博客';
  if(state.referral_simulation!==true||state.paused!==false||!state.publish_target||
    !Array.isArray(state.publishable)||!state.publishable.includes(channel))return ids;
  const now=Math.floor((Number.isFinite(state[hostTime])?state[hostTime]:Date.now())/1000);
  const deadlines=new Map();
  for(const g of state.goals){
    if(g.auto_publish===true&&g.paused===false&&!g.publish_expired&&g.publish_target===state.publish_target&&
      Array.isArray(g.publish_platforms)&&g.publish_platforms.includes(channel)&&Number.isSafeInteger(g.publish_until))deadlines.set(g.id,g.publish_until);
  }
  for(const j of state.jobs){
    const c=j.receipt_check;
    if(j.status!=='unknown'||j.kind!=='content'||j.platform!==channel||j.receipt!==''||
      c?.status!=='pending'||!['lookup','throttled'].includes(c.phase))continue;
    if(Number.isSafeInteger(c.attempts)&&Number.isSafeInteger(c.limit)&&c.attempts>=0&&c.attempts<c.limit&&
      Number.isSafeInteger(c.retry_at)&&now<c.retry_at&&c.retry_at<deadlines.get(j.goal_id))ids.add(j.id);
  }
  return ids;
}
const checkingReceipt = j => !offline&&j.status==='unknown'&&automaticChecks.has(j.id);
const statusTag = j => checkingReceipt(j)?stamp('自动核对中','blue'):stamp(...(statuses[j.status] || ['未知','quiet']));
const alertJob = j => j.status==='blocked'||(j.status==='unknown'&&!checkingReceipt(j));
const finished = j => ['ready','done','published'].includes(j.status);
// Older automatic goals granted all their channels at creation.
const liveChannels = g => g.auto_publish ? g.publish_platforms??g.platforms : [];
const draftChannels = g => g.platforms.filter(p=>!liveChannels(g).includes(p));
const publishLabel = () => snapshot?.referral_simulation?'模拟发布':'实发';
const deliveryMode = (g,p) => !liveChannels(g).includes(p)?'仅草稿':g.publish_expired?'授权已截止':'已授权'+publishLabel();
// datetime-local uses the owner's time zone. Use the offset at the chosen
// instant, including daylight saving, even when viewing from another device.
function localDateTime(seconds){
  const d=new Date(seconds*1000);
  return new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,d.getSeconds()?19:16);
}
const cutoffText = g => localDateTime(g.publish_until).replace('T',' ');
const cutoffRows = g => g.publish_until?[[publishLabel()+(g.publish_expired?'已截止':'截止'),cutoffText(g)]]:[];
function deliverySummary(live,drafts,prompt='',expired=false){
  const approved=live.length?'<span class="'+(expired?'endedScope':'liveScope')+'">'+
    (expired?'授权已截止 · ':'授权'+publishLabel()+' · ')+esc(live.join('、'))+'</span>':esc(prompt);
  const local=drafts.length?'<span>仅草稿 · '+esc(drafts.join('、'))+'</span>':'';
  return approved+local;
}
const taskName = j => j.kind==='content' ? j.platform : j.kind==='inventory'?'库存核对':'报价核算';
const btn = (action, label, cls='btn', symbol='', id='', attrs='') => `<button type="button" class="${cls}" data-action="${action}" data-id="${esc(id)}" ${attrs}>${symbol?icon(symbol,18):''}${label}</button>`;
let snapshot = null, selected = '', lastVersion = '', loading = false, changing = false;
let page = route(), jobFilter = 'all', offline = false, authNeeded = false, requestEpoch = 0;
let token = '', popTimer;
try { token = sessionStorage.getItem('qcopcToken') || ''; } catch { /* private browsing */ }
function route(){return Object.hasOwn(pages, location.hash.slice(1)) ? location.hash.slice(1) : 'home'}
function getGoal(){return snapshot?.goals.find(g=>g.id===selected)}
function getJobs(){return snapshot.jobs.filter(j=>j.goal_id===selected)}
function go(to){
  if(sheet.open) sheet.close();
  if (page===to) { render(); window.scrollTo(0,0); return; }
  location.hash = to;
}
window.addEventListener('hashchange',()=>{
  if(sheet.open) sheet.close();
  page=route();jobFilter='all';render();window.scrollTo(0,0);
});
function notify(text){
  clearTimeout(popTimer);
  const toast=$('#toast');
  toast.textContent=text;
  popTimer=setTimeout(()=>{toast.textContent=''},3800);
}
function openSheet(title, body, wide=false){
  sheet.className=wide?'wide':'';
  sheet.innerHTML=`<div class="sheethead"><h2 id="sheet-title">${esc(title)}</h2>${btn('close','','iconbtn','close','','aria-label="关闭"')}</div><div class="sheetbody">${body}<div role="alert" class="error"></div></div>`;
  if(!sheet.open)sheet.showModal();
  sheet.scrollTop=0;
}
function warn(msg){
  if(!sheet.open)return notify(msg);
  const error=sheet.querySelector('.error');
  error.textContent=msg;
  error.scrollIntoView({block:'nearest'});
}
function forget(){
  token='';snapshot=null;automaticChecks.clear();lastVersion='';selected='';requestEpoch++;
  try{sessionStorage.removeItem('qcopcToken')}catch{}
  if(sheet.open)sheet.close();
  sheet.replaceChildren();
  $('#toast').textContent='';
  showLogin();
}
function showLogin(error=''){
  authNeeded=true;
  app.innerHTML=`<div class="connect"><div class="brand">${logo}</div><img src="/orbit.svg" alt=""><h1>登录经营工作台</h1>
    <form id="login" method="post"><label for="token" class="sub">输入服务器设置的访问令牌</label>
    ${window.isSecureContext?'':'<p class="warning">当前连接未加密。建议通过 HTTPS 或受信任的私有网络访问。</p>'}
    <input required id="token" name="token" type="password" autocomplete="current-password" placeholder="QCO_TOKEN"><div class="error" role="alert">${esc(error)}</div>
    <button class="btn primary block" type="submit">连接工作台 ${icon('arrow')}</button></form></div>`;
}
async function request(endpoint, data) {
  const session=token;
  const headers={Accept:'application/json'};
  if(data)headers['Content-Type']='application/json';
  if(token)headers.Authorization='Bearer '+token;
  const controller=new AbortController(), time=setTimeout(()=>controller.abort(),15000);
  try{
    const res=await fetch('/api/'+endpoint,{method:data?'POST':'GET', headers, cache:'no-store', credentials:'omit',
      redirect:'error', body:data?JSON.stringify(data):undefined, signal:controller.signal});
    if(res.status===401&&session!==token)throw Error('登录身份已变更');
    if(res.status===401){const invalid=!!token;forget();if(invalid)showLogin('令牌无效或已过期，请核对后重试。');throw Error('需要有效令牌')}
    const json=await res.json();
    if(session!==token)throw Error('登录身份已变更');
    if([402,507].includes(res.status)&&endpoint!=='emergency-pause'){
      requestEpoch++;authNeeded=true;snapshot=null;automaticChecks.clear();lastVersion='';
      if(sheet.open)sheet.close();
      sheet.replaceChildren();
      app.innerHTML=`<div class="connect"><div class="brand">${logo}</div><h2>工作台访问受限</h2><p>${esc(json.error)}</p>
        <p>可立即停止主机的新派工。在途操作及独立渠道服务仍需核实。</p>
        ${btn('emergency','紧急暂停主机','btn primary block','pause')}<p role="status" id="stopResult"></p>
        ${btn('reload','重新连接')}${btn('logout','切换登录')}</div>`;
      throw Error('访问受限');
    }
    if(!res.ok)throw Error(json.error||'操作失败，请稍后重试。');
    // Use the host clock for receipt deadlines without making the whole
    // snapshot look changed on every poll.
    if(json?.referral_simulation===true)json[hostTime]=Date.parse(res.headers.get('Date'));
    return json;
  }catch(e){
    if(e.name==='AbortError'||e instanceof TypeError)throw Error('无法连接服务器，请检查网络。');
    throw e;
  }finally{clearTimeout(time)}
}
function accept(data, force=false){
  const version=JSON.stringify(data);
  // Even identical JSON can cross a retry boundary between two polls.
  const checks=scheduledChecks(data);
  const changed=force||version!==lastVersion||offline||authNeeded||checks.size!==automaticChecks.size;
  automaticChecks=checks;
  snapshot=data;snapshot.assignments??=[];lastVersion=version;authNeeded=offline=false;
  if(!getGoal())selected=data.goals[0]?.id||'';
  if(changed){
    render();
    if(sheet.open)checkInvitation();
    if(sheet.open)refreshSimReceipt();
    const detail=sheet.open&&sheet.querySelector('[data-assignment]');
    if(detail)showAssignment(detail.dataset.assignment,true);
  }
}
async function refresh(login=false){
  if((loading&&!login)||changing||(authNeeded&&!login))return;
  const epoch=requestEpoch;
  loading=true;
  try{
    const data=await request('state');
    if(epoch!==requestEpoch)return;
    accept(data);
  } catch(e){
    if(epoch!==requestEpoch)return;
    if(login){showLogin(e.message);return}
    if(snapshot){offline=true;render()}
    else app.innerHTML=`<div class="connect"><div class="brand">${logo}</div><h2>连接暂时中断</h2><p>${esc(e.message)}</p>${btn('retry','重新连接')}</div>`;
  }finally{loading=false}
}
// Avoid applying a stale GET that finishes after a write.
async function act(endpoint,data,message,created=false){
  if(changing)return;
  if(offline){warn('连接已中断。恢复后请核对最新状态。');return}
  changing=true;requestEpoch++;
  const submit=sheet.querySelector('[type=submit]');
  if(submit)submit.disabled=true;
  try{
    const result=await request(endpoint,data);
    if(created){
      selected=result.goals.find(g=>g.request_id===data.request_id)?.id||result.goals[0]?.id||'';
      jobFilter='all';
    }
    if(sheet.open)sheet.close();
    accept(result,true);
    if(created)go('home');
    notify(message);
  }catch(e){if(!authNeeded)warn(e.message)}
  finally{changing=false;if(submit)submit.disabled=false}
}
const navLink=(key,short=false)=>`<a href="#${key}" class="navitem ${page===key?'active':''}" ${page===key?'aria-current="page"':''}>${icon(key,22)}<span>${short?({home:'经营',agent:'调度',sales:'销售',media:'宣发'})[key]:pages[key]}</span></a>`;
function render(){
  if(!snapshot)return;
  const alerts=sheet.open&&sheet.querySelector('[data-alert-list]');
  if(alerts){
    const rows=alertRows();
    if(alerts.innerHTML!==rows){
      const focused=alerts.contains(document.activeElement)&&document.activeElement.dataset;
      alerts.innerHTML=rows;
      if(focused)[...alerts.querySelectorAll('[data-action]')].find(el=>
        el.dataset.action===focused.action&&el.dataset.id===focused.id)?.focus({preventScroll:true});
    }
  }
  const goal=getGoal(), jobs=getJobs(), events=snapshot.events.filter(e=>e.goal_id===selected||!e.goal_id);
  const counts={done:jobs.filter(finished).length, pending:jobs.filter(alertJob).length, active:jobs.filter(j=>!finished(j)&&!alertJob(j)).length};
  const overview=page==='home'&&snapshot.goals.length>1;
  const standalone=page==='erp'||page==='desk'||page==='devices';
  const hasWork=page==='desk'||(page==='home'&&snapshot.assignments.length);
  const paused=snapshot.paused||(!standalone&&!hasWork&&(overview?snapshot.goals.every(g=>g.paused):goal?.paused));
  const active=(hasWork&&snapshot.assignments.some(a=>workActive(a)&&!a.paused))||(!standalone&&(overview?snapshot.jobs.some(j=>!alertJob(j)&&!finished(j)):counts.active));
  const banner=offline?'已断开':snapshot.paused?'已全局暂停':paused?'目标已暂停':!goal&&!snapshot.assignments.length?'已就绪':active?'托管运行中':'托管已开启';
  const content=goal||standalone ? ({home,agent,desk,rules,media,sales,history:recap,devices,erp:erpPage})[page](goal,jobs,events,counts) : home(null,[],[],counts);
  const selector=goal&&!overview&&!standalone?`<div class="scope">${icon('target',18)}
    <select aria-label="切换目标" id="goal-picker">${snapshot.goals.map(g=>`<option value="${esc(g.id)}" ${g.id===selected?'selected':''}>${esc(g.title)}${snapshot.goals.length>1?' · '+clock(g.created_at):''}${g.paused?' · 暂停':''}</option>`).join('')}</select>${icon('down',16)}</div>`:'';
  document.title=pages[page]+' · QCOPC';
  app.innerHTML=`<aside>
    <a class="brand" href="#home">${logo}</a>
    <div class="sidecaption">一人公司</div>
    <nav class="navlist">${Object.keys(pages).map(k=>navLink(k)).join('')}</nav>
    <div class="sidefoot">${btn('sync',offline?'连接中断':'服务已连接','sideinfo',offline?'warning':'graph')}
    ${token?btn('logout','断开登录','sideinfo','logout'):''}</div>
  </aside><main><div class="view">
    <header><div class="heading"><h1>${pages[page]}</h1><span class="mode ${paused||offline?'paused':''}"><i></i>${banner}</span></div>
    <div class="controls">
    ${snapshot.inbox&&page==='home'?btn('inbox','收件箱','btn','bell','','aria-label="收件箱"'):''}
    ${page==='erp'?'<button class="btn primary" data-erp="order">新建订单</button>':page==='desk'?btn('delegate','新建委派','btn primary','plus'):btn('new','新建目标','btn primary','plus')}
    ${btn('pause',snapshot.paused?'恢复全部':'暂停全部','btn',snapshot.paused?'play':'pause','',snapshot.paused?'aria-label="恢复全部"':'aria-label="暂停全部"')}
    </div></header>
    ${snapshot.referral_simulation?'<div class="warning">本地模拟环境 · 使用虚构资料，订单和佣金均为演练数据。</div>':''}
    ${offline?'<div class="warning">服务断线，以下为最后一次同步的记录。正在重连…</div>':''}
    ${selector}
    ${content}</div></main><nav class="bottomnav">${['home','agent','media','sales'].map(k=>navLink(k,true)).join('')}${btn('more','<span>更多</span>','navitem'+(['history','devices','rules','desk','erp'].includes(page)?' active':''),'more')}</nav>`;
}
function empty(text='暂无记录'){return '<div class="empty">'+esc(text)+'</div>'}
function section(title,symbol,body,action='',cls=''){
  return `<section class="panel ${cls}"><div class="panelhead"><h2>${icon(symbol,23)}${title}</h2>${action}</div>${body}</section>`;
}
const metric=(label,n,unit='项')=>`<div><span>${label}</span><b>${fmt(n)}<small>${unit}</small></b></div>`;
function logRows(rows,full=false){
  return rows.length?`<div class="eventlist">${rows.map(e=>`<div class="event ${e.level==='warn'?'warn':''}"><time>${clock(e.at,full)}</time><span class="mark">${icon(e.level==='warn'?'warning':e.level==='ok'?'tick':'graph',15)}</span><div>${esc(e.message)}</div></div>`).join('')}</div>`:empty('运行记录会出现在这里。');
}
function goalRows(limit){
  const tally=new Map(snapshot.goals.map(g=>[g.id,{done:0,pending:0,total:0}]));
  for(const job of snapshot.jobs){
    const count=tally.get(job.goal_id);
    if(!count)continue;
    count.total++;
    if(finished(job))count.done++;
    if(alertJob(job))count.pending++;
  }
  for(const t of snapshot.fleet.tasks){
    const count=tally.get(t.goal);
    if(!count)continue;
    count.total++;
    if(fleetClosed(t))count.done++;
    if(fleetException(t))count.pending++;
  }
  const goals=snapshot.goals.slice().sort((a,b)=>tally.get(b.id).pending-tally.get(a.id).pending);
  return '<div class="goalrows">'+goals.slice(0,limit).map(g=>{
    const {done,pending,total}=tally.get(g.id);
    const state=pending?stamp(pending+' 项待处理','amber'):g.paused||snapshot.paused?stamp('已暂停'):done===total?stamp('已完成','mint'):stamp('推进中','blue');
    return `<button data-action="switch" data-id="${esc(g.id)}">
      <div><b>${esc(g.title)}</b><p>${esc(g.product)} · ${clock(g.created_at)}</p></div>
      <span class="sub">完成 ${done} / ${total}</span>${state}${icon('right',16)}</button>`;
  }).join('')+'</div>';
}
// The home count, drill-down and downloaded report share the same selection.
function pendingItems(){
  const jobs=snapshot.jobs.filter(alertJob);
  const work=snapshot.assignments.filter(a=>a.stage==='blocked');
  const production=snapshot.fleet.tasks.filter(fleetException);
  return {jobs,work,production,total:jobs.length+work.length+production.length};
}
function alertRows(){
  const names=new Map(snapshot.goals.map(g=>[g.id,g.title]));
  const {jobs,work,production,total}=pendingItems();
  if(!total)return empty('目前没有待处理事项。');
  const activities=jobs.length?jobRows(jobs.map(j=>({...j,goalTitle:names.get(j.goal_id)}))):'';
  const assignments=work.length?'<h3 class="work-heading">通用委派</h3>'+workRows(work):'';
  return activities+assignments+productionRows(production);
}
function home(g,jobs,events){
  const all=snapshot.goals, overview=all.length>1;
  const paused=new Set(all.filter(goal=>goal.paused).map(goal=>goal.id));
  const active=snapshot.jobs.filter(j=>!finished(j)&&!alertJob(j));
  const work=workCounts();
  const production=snapshot.fleet.tasks, making=production.filter(t=>!fleetClosed(t)&&!fleetException(t));
  const priority=pendingItems().total;
  const hasWork=snapshot.assignments.length>0, busy=making.some(t=>!paused.has(t.goal))||active.some(j=>!paused.has(j.goal_id))||work.active>0;
  const waiting=snapshot.paused||work.paused||active.some(j=>paused.has(j.goal_id));
  const headline=offline?'正在恢复连接':!g&&!hasWork?'把目标交给 AI 团队':snapshot.paused?'全部任务已暂停':priority?priority+' 项需要你处理':busy?'任务正在自主推进':waiting?'任务等待恢复':!hasWork&&paused.size===all.length?'目标已暂停':'目前无需你处理';
  const stats=g||hasWork?`<div class="metrics">${metric('已完成',snapshot.jobs.filter(finished).length+work.done+production.filter(fleetClosed).length)}${metric(waiting?'待推进':'推进中',active.length+work.active+work.paused+making.length)}${metric('待处理',priority)}</div>`:
    `<p class="lead">一次交代商品、利润底线和渠道。工作台自动核对库存、测算报价、生成内容并质检。</p>
      <div class="heroactions">${btn('new','设定经营目标','btn primary','plus')}${btn('demo','体验示例','btn','play')}</div>
      <div class="safety">${icon('shield',15)}示例使用模板，不会对外发布或扣费</div>`;
  const goalMenu=hasWork?`<div class="goaltext"><strong>全部工作</strong><span>${all.length} 个经营目标　·　${snapshot.assignments.length} 项通用委派</span></div>`:overview?`<div class="goaltext overview"><strong>全部经营目标</strong><span>共 ${all.length} 个目标　·　${snapshot.paused?all.length:paused.size} 个暂停　·　${all.filter(goal=>goal.order).length} 笔订单</span></div>`:
    g?`<div class="goaltext"><strong>${esc(g.title)}</strong><span>预算 ${money(g.budget_cents)}　·　毛利底线 ${g.margin_pct}%</span></div>`:'<span class="eyebrow">QCOPC　/　自主经营</span>';
  const action=priority?btn('alerts','查看全部异常','btn amberbtn','warning'):!g&&hasWork?btn('page','查看委派进度 '+icon('right',16),'subbtn','','desk'):overview?btn('goals','查看全部目标 '+icon('right',16),'subbtn'):btn('page','查看 Agent 调度 '+icon('right',16),'subbtn','','agent');
  const names=new Map(all.map(goal=>[goal.id,goal.title]));
  const recent=overview?snapshot.events.slice(0,6).map(e=>({...e,message:[names.get(e.goal_id),e.message].filter(Boolean).join(' · ')})):events.slice(0,6);
  return `<section class="hero">
    <img class="orbit" src="/orbit.svg" alt="">
    <div class="herotext">${goalMenu}<h2>${headline}</h2>${stats}
    ${g||hasWork?action:''}</div></section>`+
    (hasWork?section('通用委派','desk',workMetrics(work),btn('page','查看委派 '+icon('right',16),'subbtn','','desk')):'')+
    (overview?section('目标进度','target',goalRows(5),all.length>5?btn('goals','全部 '+all.length+' 个 '+icon('right',16),'subbtn'):''):'')+
    (g?section('最近处理记录','agent',logRows(recent),overview?'':btn('page','全部记录 '+icon('right',16),'subbtn','','history')) : hasWork?'':
      section('设定一次，自动推进','agent',`<div class="features">
       ${[['media','多平台宣发','按渠道生成标题、文案和素材建议。'],['sales','销售与履约','核对可用库存，按毛利底线测算报价。'],['shield','独立验收','自动检查和修复，仅把异常留给你。']].map(([i,t,d])=>`<div><div class="featureicon">${icon(i)}</div><b>${t}</b><p>${d}</p></div>`).join('')}</div>`));
}

function jobRows(list){
  if(!list.length)return empty('没有符合条件的任务。');
  return '<div class="joblist">'+list.map(j=>`<button class="jobrow" data-action="job" data-id="${esc(j.id)}">
    <div class="jobname">${icon(j.kind==='inventory'?'box':j.kind==='quote'?'wallet':'file',19)}${esc(taskName(j))}</div>
    <div class="jobdetail">${esc(j.detail)}<div class="sub">${esc([j.goalTitle,j.worker,j.model].filter(Boolean).join(' · ')||'等待分配')}</div></div>
    <time>${clock(j.updated_at)}</time>${statusTag(j)}${icon('right',17)}</button>`).join('')+'</div>';
}
function agent(g,jobs,events,counts){
  const drafts=jobs.filter(j=>j.kind==='content');
  const mixed=g.auto_publish&&draftChannels(g).length>0;
  const tasks=[['box','库存核对',jobs.find(j=>j.kind==='inventory')],['wallet','报价核算',jobs.find(j=>j.kind==='quote')],['file','宣发创作',null]];
  const inspected=drafts.filter(j=>j.draft&&['ready','published','publishing','unknown','scheduled'].includes(j.status)).length;
  const flow=`<div class="flow">
    <div class="node chief">${logo.split('<b>')[0]}<b>自动调度</b><small>${jobs.length} 项任务</small></div>
    <div class="connector">${icon('arrow')}</div>
    <div class="nodegroup">${tasks.map(([i,label,j])=>`<div class="node"><span>${icon(i,20)}${label}</span>${j?statusTag(j):'<small>'+drafts.length+' 个渠道</small>'}</div>`).join('')}</div>
    <div class="connector">${icon('arrow')}</div>
    <div class="node final">${icon('shield',28)}<b>规则验收</b><small>内容通过 ${inspected} / ${drafts.length}</small></div>
    <div class="connector">${icon('arrow')}</div>
    <div class="node final">${icon('media',28)}<b>${g.publish_expired?'实发已截止':mixed?'分渠道交付':g.auto_publish?'自动发布':'本地交付'}</b><small>${g.auto_publish?drafts.filter(j=>j.status==='published').length+' / '+liveChannels(g).length+' 已发布':inspected+' 份可导出'}</small></div>
  </div>`;
  const filters=[['all','全部',jobs.length],['active','推进中',counts.active],['alert','待处理',counts.pending],['done','完成',counts.done]];
  const shown=jobs.filter(j=>jobFilter==='active'?!alertJob(j)&&!finished(j):jobFilter==='alert'?alertJob(j):jobFilter==='done'?finished(j):true);
  return section(esc(g.title),'agent',flow,goalPause(g),'gridpanel')+productionPanel(g)+
    section('任务明细','file',jobRows(shown),`<div class="filters">${filters.map(([id,name,count])=>btn('filter',name+' '+count,'mini '+(jobFilter===id?'chosen':''),'',id)).join('')}</div>`);
}
function goalPause(g){
  return btn('toggleGoal',g.paused?'恢复目标':'暂停目标','btn small',g.paused?'play':'pause',g.id);
}
function dataRows(items){
  return '<div class="details">'+items.map(([label,val])=>`<div><span>${esc(label)}</span><b>${esc(val)}</b></div>`).join('')+'</div>';
}
function rules(g){
  return section(esc(g.title),'target',`<div class="twocol">
    ${dataRows([['商品',g.product],['受众',g.audience||'未填写'],['卖点',g.selling_points||'未填写'],['经营预算',money(g.budget_cents)],['最低毛利率',g.margin_pct+'%']])}
    ${dataRows([['文案生成',g.node_copy?'节点 AI':g.use_models?'优先调用模型':'本地模板'],['宣发重点',g.campaign_brief||'未填写'],[g.publish_expired?'原授权渠道':'授权实发',liveChannels(g).join('、')||'关闭'],['仅交付草稿',draftChannels(g).join('、')||'无'],['首条排期',clock(Math.max(g.start_at,g.created_at))],['渠道间隔',g.interval_min?g.interval_min+' 分钟':'同时'],...cutoffRows(g)])}
    </div><p class="hint">当前目标的授权和价格在创建时锁定。要变更条件，可沿用资料新建目标。经营预算仅用于记录，工作台不会购买广告。</p>
    <div class="actions">${btn('clone','沿用资料新建','btn primary','copy',g.id)}${goalPause(g)}</div>`)+
    section('自动处理范围','shield',`<div class="notes"><p>模型仅接收公开商品资料。未开启模型时使用本地文案模板。内容经规则检查后交付，无法修复的任务保留在待处理列表。</p>
    <p>只有服务器明确授权的渠道可以实发，并且必须收到平台回执才标记已发布。若结果未知，不会自动重发。</p>
    <p>报价只参与测算。登记订单、发货和回款不会操作银行、快递或客户账号。</p></div>`);
}
const mediaColors=['#fb4861','#343948','#27a2d7','#ed6d38','#2b3244','#c87a20','#f54737','#ef8021','#169267','#f8602a','#e87526','#d23939','#ec404b','#b9489e','#394056','#cc651e'];
const mediaSymbols=['红','抖','B','微','X','a','拼','视','公','快','淘','京','▶','IG','T','批','TG','M'];
function media(g,jobs){
  const list=jobs.filter(j=>j.kind==='content').sort((a,b)=>
    Number(!a.due_at)-Number(!b.due_at)||a.due_at-b.due_at);
  const exportable=list.filter(j=>j.draft);
  const cards=list.map(j=>{
    const i=snapshot.platforms.indexOf(j.platform);
    return `<button class="mediaCard" data-action="job" data-id="${esc(j.id)}">
      <div class="split"><div class="line"><span class="channel" style="--channel:${mediaColors[i]||'#484ea9'}">${mediaSymbols[i]||'•'}</span><b>${esc(j.platform)}</b></div>${statusTag(j)}</div>
      <div class="mediaCopy"><h3>${esc(j.draft?.title||taskName(j)+' · '+(statuses[j.status]?.[0]||'任务'))}</h3>
        <p class="clamp">${esc(j.draft?.body||j.detail)}</p></div>
      <div class="split sub">${g.auto_publish?deliveryMode(g,j.platform):esc(j.draft?.kind||'文案')}${j.due_at?`<span class="line">${icon('clock',15)}${clock(j.due_at)}</span>`:''}</div>
    </button>`;
  }).join('');
  let mode=g.auto_publish?deliverySummary(liveChannels(g),draftChannels(g),'',g.publish_expired):'仅生成内容包，以下为建议排期。尚未授权对外发布。';
  if(g.publish_until)mode+='<span>'+publishLabel()+'截止 · '+cutoffText(g)+(g.publish_expired?'，未提交的内容仅留草稿。':'')+'</span>';
  return `<div class="toolbar"><div><h2>${esc(g.product)} · ${list.length} 个渠道</h2><p class="channelSummary">${mode}</p></div>${btn('export','导出文案','btn','download','',exportable.length?'':'disabled')}</div>
    ${productionPanel(g)}<div class="mediaGrid">${cards}</div>`;
}
function quotePrice(g){return Math.max(g.offer_cents||g.price_cents,Math.ceil(g.cost_cents*100/(100-g.margin_pct)))}
function sales(g,jobs){
  const available=g.stock-g.reserved;
  const order=g.order;
  const localReady=['inventory','quote'].every(k=>jobs.some(j=>j.kind===k&&j.status==='done'));
  const canConfirm=g.qty>0&&available>=g.qty&&localReady;
  const message=!g.qty?'未填写客户需求数量，可沿用商品资料新建目标。':available<g.qty?'现有库存不足，还差 '+fmt(g.qty-available)+' 件。暂不确认订单。':!localReady?'等待库存与报价核对完成。':'请在客户接受报价后再登记订单。';
  const details=section(esc(g.product),'sales',`<div class="twocol">
    ${dataRows([['商品标价',money(g.price_cents)],['综合成本',money(g.cost_cents)],['毛利底线',g.margin_pct+'%'],['当前可用',fmt(available)+' 件']])}
    ${dataRows([['客户需求',fmt(g.qty)+' 件'],['客户出价',g.offer_cents?money(g.offer_cents):'未提供'],['建议单价',money(quotePrice(g))],['预计总额',money(quotePrice(g)*g.qty)]])}
    </div>${order?'':`<div class="toolbar"><p>${message}</p><div class="actions">${btn('stock','更新库存','btn','box',g.id)}${canConfirm?btn('confirm','登记本地订单','btn primary','plus',g.id):!g.qty?btn('clone','沿用资料新建','btn','copy',g.id):''}</div></div>`}`);
  if(!order)return details+section('自动核对结果','shield',jobRows(jobs.filter(j=>j.kind!=='content')));
  const due=order.total_cents-order.paid_cents;
  return section('订单与回款','wallet',`<div class="metrics money">
      <div><span>成交金额</span><b>${money(order.total_cents)}</b></div><div><span>已收款</span><b>${money(order.paid_cents)}</b></div><div><span>待收款</span><b>${money(due)}</b></div>
    </div><progress value="${order.paid_cents}" max="${order.total_cents||1}"></progress>
    <div class="toolbar"><p>仅作业务记录，不会发起收款或寄送。</p><div class="actions">${order.shipped?'':btn('ship','登记发货','btn','box',g.id)}${due?btn('collect','登记回款','btn primary','wallet',g.id):stamp('已收齐','mint')}</div></div>`,stamp(order.shipped?'已发货':'待发货',order.shipped?'mint':'blue'))+details;
}
function recap(g,jobs,events,counts){
  const done=jobs.filter(j=>j.status==='published').length;
  return section('当前目标','history',`<div class="metrics money">${metric('下达任务',jobs.length)}${metric('已验收与完成',counts.done)}${metric('平台发布',done,'份')}</div>`,stamp(clock(g.created_at)+' 创建'))+
    section('执行记录','clock',logRows(events,true));
}

// General assignments are independent of products and channel publishing.
const stages={
  planning:'拆解任务',writing:'撰写中',reviewing:'复核中',
  revising:'修改中',done:'已交付',blocked:'待处理'
};
const workActive=a=>!['blocked','done'].includes(a.stage);
function workCounts(){
  const counts={done:0,active:0,paused:0,pending:0};
  for(const a of snapshot.assignments){
    if(a.stage==='done')counts.done++;
    else if(a.stage==='blocked')counts.pending++;
    else if(snapshot.paused||a.paused)counts.paused++;
    else counts.active++;
  }
  return counts;
}
function workMetrics(c){
  return `<div class="metrics money">${metric('进行中',c.active)}${metric('待处理',c.pending)}${metric('已交付',c.done)}</div>`+
    (c.paused?`<p>另有 ${c.paused} 项已暂停</p>`:'');
}
function workTag(a){
  if(workActive(a)&&(a.paused||snapshot.paused))return stamp('已暂停');
  return stamp(stages[a.stage]||'处理中',a.stage==='blocked'?'amber':a.stage==='done'?'mint':'blue');
}
function workRows(tasks){
  return tasks.length?`<div class="goalrows">${tasks.map(a=>`
    <button data-action="work" data-id="${esc(a.id)}">
      <div><b>${esc(a.title)}</b><p>${esc(a.kind)} · ${clock(a.updated_at)} · ${esc(a.detail)}</p></div>
      <span class="sub">${a.attempts} 轮</span>${workTag(a)}${icon('right',16)}
    </button>`).join('')}</div>`:empty('暂无委派。可从需求分析、资料整理、文档起草或运营方案开始。');
}
function desk(){
  const tasks=snapshot.assignments.slice().sort((a,b)=>Number(b.stage==='blocked')-Number(a.stage==='blocked')||b.updated_at-a.updated_at);
  const model=snapshot.models.length?snapshot.models.join('、'):'尚未配置模型，可在「设备与云」查看接入状态。';
  const list=workRows(tasks);
  return section('文字任务','desk',
    `<p class="hint">交代目标、资料和交付要求。Agent 自动拆解、撰写、复核并修订，只交付文字，不浏览网页、不运行代码。</p>
    ${workMetrics(workCounts())}<p>可用模型　${esc(model)}</p>`,
    btn('page','设备与云 '+icon('right',16),'subbtn','','devices'))+
    section('委派记录','agent',list)+
    section('经营日报','history','<p class="report-note">按此设备日期汇总已有记录、待处理事项和订单余额。仅在浏览器内生成，不发送给模型。</p>',btn('daily','导出日报','btn small','download'));
}
function newAssignment(){
  if(!snapshot.models.length){
    openSheet('新建委派',`<p>服务器尚未配置模型。接入后即可提交开发、调研、文档或运营类文字任务。</p>
      <div class="actions">${btn('page','查看接入状态','btn','devices','devices')}${btn('daily','导出本地日报','btn primary','download')}</div>`);
    return;
  }
  openSheet('新建委派',`<form id="assignment" data-request="${uid()}" data-models="${esc(JSON.stringify(snapshot.models))}">
    <div class="work-kinds">${['开发','调研','文档','运营'].map((kind,i)=>`<label><input type="radio" name="kind" value="${kind}" ${i===0?'checked':''}>${kind}</label>`).join('')}</div>
    ${field('title','标题','','required maxlength="80" placeholder="例如 制定客户回访方案"')}
    <label class="field">任务要求<textarea rows="7" required maxlength="8000" name="brief" placeholder="交代背景、可用资料、交付格式和验收标准。请勿填写密钥或敏感个人信息。"></textarea></label>
    <p class="hint">只交付文字，不浏览网页、不运行代码。模型会根据你提供的材料起草并复核，调用可能产生费用。${snapshot.paused?'全局暂停中，恢复后开始执行。':''}</p>
    <label class="check"><input required name="consent" type="checkbox"><span>同意将本次类别、标题、任务要求及中间稿发送给已配置的模型（${esc(snapshot.models.join('、'))}）。</span></label>
    <button class="btn primary block" type="submit">确认并委派 ${icon('arrow')}</button></form>`,true);
}
function showAssignment(id,refreshing=false){
  const a=snapshot.assignments.find(item=>item.id===id);
  if(!a)return;
  const old=sheet.querySelector('[data-assignment]');
  if(refreshing&&old?.dataset.version===JSON.stringify([a.updated_at,a.stage,a.attempts,a.paused,snapshot.paused,snapshot.models]))return;
  const scroll=refreshing?sheet.scrollTop:0;
  const toggle=workActive(a)?btn('workPause',a.paused?'恢复委派':'暂停委派','btn small',a.paused?'play':'pause',id):'';
  const retry=a.stage==='blocked'?btn('workRetry','重新委派','btn small primary','play',id,snapshot.models.length?'':'disabled'):'';
  const delivery=a.result?`<div class="actions">${btn('workCopy','复制文字','btn small','copy',id)}${btn('workExport','导出文本','btn small','download',id)}</div>`:'';
  const blocks=[[a.stage==='done'?'交付内容':'当前草稿',a.result],['复核反馈',a.feedback],['任务计划',a.plan],['原始要求',a.brief]];
  openSheet('委派详情',`<div data-assignment="${esc(id)}">
    <div class="split"><b>${esc(a.title)}</b>${workTag(a)}</div>
    <p>${esc(a.kind)} · ${esc(a.model||'待分配')} · ${a.attempts} 轮 · ${clock(a.updated_at)}</p>
    <p class="hint">${esc(a.detail)}</p>
    ${toggle}${retry}${delivery}
    ${blocks.filter(([,v])=>v).map(([title,value])=>`<h3 class="work-heading">${title}</h3><div class="work-text">${esc(value)}</div>`).join('')}
  </div>`,true);
  sheet.querySelector('[data-assignment]').dataset.version=JSON.stringify([a.updated_at,a.stage,a.attempts,a.paused,snapshot.paused,snapshot.models]);
  sheet.scrollTop=scroll;
}
function dailyReport(){
  const now=new Date(),date=now.toLocaleDateString('zh-CN');
  const today=s=>new Date(s*1000).toDateString()===now.toDateString();
  const c=workCounts(),g=snapshot.goals;
  const names=new Map(g.map(v=>[v.id,v.title]));
  const pending=pendingItems(), platforms=new Map(snapshot.jobs.map(j=>[j.id,j.platform]));
  const issue=(item,...fields)=>fields.filter(Boolean).join(' · ').replace(/[\r\n\u2028\u2029]+/g,' ')+' ['+item.id+']';
  const issues=pending.jobs.map(j=>issue(j,names.get(j.goal_id),taskName(j),j.detail));
  for(const a of pending.work)issues.push(issue(a,a.kind,a.title,a.detail));
  for(const t of pending.production)issues.push(issue(t,names.get(t.goal),fleetTitle(t),platforms.get(t.job),fleetIssueLabel(t),t.detail));
  const list=snapshot.events.filter(e=>today(e.at)).map(e=>[clock(e.at,false),names.get(e.goal_id),e.message].filter(Boolean).join(' · '));
  const orders=g.filter(v=>v.order);
  const text=[
    'QCOPC 经营日报　'+date,
    '截至 '+now.toLocaleTimeString('zh-CN')+'，仅汇总工作台当前可见记录。',
    '经营目标　'+g.length+' 个，今日新增 '+g.filter(v=>today(v.created_at)).length+' 个',
    '通用委派　进行中 '+c.active+' / 暂停 '+c.paused+' / 待处理 '+c.pending+' / 已交付 '+c.done,
    '订单余额　'+orders.length+' 笔订单，累计待收 '+money(orders.reduce((sum,v)=>sum+v.order.total_cents-v.order.paid_cents,0)),
    '','待处理事项',...(issues.length?issues:['无']),
    '','今日经营记录',...(list.length?list:['暂无记录'])
  ].join('\n');
  saveText('经营日报-'+date,text);
}

function devices(){
  const nodes=[{name:'调度服务所在设备',online:!offline,local:true},...snapshot.workers];
  const list=nodes.map(w=>`<div class="device">
    <div class="featureicon">${icon(w.local?'computer':'devices',24)}</div>
    <div><b>${esc(w.name)}</b><p>${w.local?'自动调度、规则验收和本地计算':esc(w.capabilities.map(c=>c==='content'?'宣发文案':c).join('、'))+' · 最近在线 '+clock(w.last_seen)}</p></div>
    ${stamp(w.online?'在线':'离线',w.online?'mint':'quiet')}</div>`).join('');
  return (snapshot.inbox?section('社媒互动','bell','<p class="hint">查看私信与评论，手动同步及回复。</p>',btn('inbox','打开收件箱','btn small','bell')):'')+fleetPanel()+section('执行设备','devices',list)+section('接入能力','agent',dataRows([
    ['外部模型',snapshot.models.join('、')||'未配置，使用本地模板'],
    ['实发白名单',snapshot.publishable.join('、')||'尚未启用'],
    ['访问模式',token?'令牌登录':'本机直连']
  ])+'<p class="hint">扩展节点、模型和发布桥由服务端管理。界面不会展示密钥。</p>');
}

const idPath=id=>encodeURIComponent(id);
function demoGoal(){
  return {
    title:'A1 新品获客',product:'A1 头戴式耳机',selling_points:'雾银和岩黑两款配色',audience:'日常通勤人群',
    price_cents:69900,cost_cents:42000,stock:860,reserved:200,qty:500,offer_cents:52000,
    margin_pct:25,budget_cents:300000,platforms:snapshot.platforms.slice(0,7),
    start_at:0,interval_min:60,auto_publish:false,use_models:false,request_id:uid()
  };
}
function field(name,label,value='',params='',wide=false){
  return `<label class="field ${wide?'span':''}">${label}<input name="${name}" value="${esc(value)}" ${params}></label>`;
}
function amount(name,label,value,limit=1000000,step='0.01',min=0){
  return field(name,label,value,`type="number" step="${step}" min="${min}" max="${limit}" required inputmode="${step==='1'?'numeric':'decimal'}"`);
}
function campaignPicker(){
  if(!snapshot.goals.length)return '';
  return `<div class="campaignReuse">
    <select aria-label="选择要沿用的商品">${snapshot.goals.map(g=>
      `<option value="${esc(g.id)}" ${selected===g.id?'selected':''}>${esc(g.product)} · ${esc(g.title)}</option>`).join('')}</select>
    ${btn('reuseCampaign','沿用商品','subbtn','power')}
  </div>`;
}
function showCampaignReview(form){
  const data=new FormData(form);
  const text=data.has('node_copy')?'节点 AI 文案':data.has('use_models')?'主机模型':'主机模板';
  const creative=data.get('creative')||'';
  const asset=(creative.startsWith('ai_')?'AI 配图 · ':'')+(fleetLabels[creative.replace(/^ai_/,'')]||'仅文案');
  form.querySelector('.campaignReview').innerHTML=`
    <b>${esc(data.get('product'))} · ${money(cents(data.get('price')))}</b>
    <p>可用库存 ${fmt(+data.get('stock')-data.get('reserved'))} 件 · 毛利底线 ${fmt(data.get('margin'))}%</p>
    <p>${esc(data.getAll('platforms').join('、')||'未选渠道')} · ${+data.get('interval')?'间隔 '+fmt(data.get('interval'))+' 分钟':'同一排期'}</p>
    <p class="line">${icon('power',16)}${esc(text+' · '+asset)}</p>`;
}
function publishOptions(platforms){
  if(!snapshot.publishable.length)return '';
  const options=platforms.filter(p=>snapshot.publishable.includes(p)).map(p=>{
    const scope=snapshot.publish_scopes[p];
    return `<label class="check"><input disabled type="checkbox" name="publish_platforms" value="${esc(p)}"><span>${esc(p)}${scope?'<small>'+esc(scope)+'</small>':''}</span></label>`;
  }).join('');
  return `<label class="check"><input type="checkbox" name="auto_publish" value="${esc(snapshot.publish_target)}"><span>本次按渠道授权自动发布<small>可授权 · ${esc(snapshot.publishable.join('、'))}</small></span></label>
    <fieldset class="publishOptions" hidden disabled>
      <legend>${publishLabel()}账号 · ${esc(snapshot.publish_target.split('#')[0])}</legend>
      <p>只向勾选的渠道发布，草稿不占排期。</p>
      ${options}<p class="channelSummary" role="status"></p>
      ${field('publish_until',snapshot.referral_simulation?'模拟截止时间（本地时间，必填）':'实发截止时间（本地时间，选填）','','type="datetime-local" autocomplete="off"')}
      <p>${snapshot.referral_simulation?'仅向本机模拟博客提交，截止后保留草稿。':'到时停止提交，未发内容保留为草稿。留空则不设截止时间。'}</p>
    </fieldset>`;
}
function updatePublishOptions(form,enabling){
  const panel=form.querySelector('.publishOptions');
  if(!panel)return;
  const data=new FormData(form);
  panel.hidden=!data.has('auto_publish');
  panel.disabled=panel.hidden;
  const channels=data.getAll('platforms');
  const eligible=channels.filter(p=>snapshot.publishable.includes(p));
  const available=eligible.filter(p=>!data.get('creative')||mediaChannel(p));
  const live=[];
  for(const input of panel.querySelectorAll('[name="publish_platforms"]')){
    input.disabled=panel.hidden||!available.includes(input.value);
    input.parentElement.hidden=input.disabled;
    // Only suggest a sole destination on explicit opt-in. Subsequent channel
    // or asset changes may remove grants but must never add one.
    if(input.disabled)input.checked=false;
    else if(enabling)input.checked=available.length===1;
    if(input.checked)live.push(input.value);
  }
  const drafts=channels.filter(p=>!live.includes(p));
  const prompt=available.length?'请勾选'+publishLabel()+'渠道。':'当前没有可'+publishLabel()+'的渠道，请调整渠道或素材。';
  const hint=eligible.length>available.length?'<span>带素材实发仅支持 Telegram 和 Mastodon。</span>':'';
  panel.querySelector('[role=status]').innerHTML=deliverySummary(live,drafts,prompt)+hint;
}
function createForm(g={},repeat=false){
  const selectedPlatforms=g.platforms||snapshot.platforms.slice(0,7);
  const platforms=repeat?[...new Set([...selectedPlatforms,...snapshot.platforms])]:snapshot.platforms;
  const modelOption=snapshot.models.length?`<label class="check"><input type="checkbox" name="use_models">使用已配置模型处理公开商品资料</label>`:'';
  const brief=field('campaign_brief','本次宣发重点（公开）','','maxlength="200" placeholder="例如 面向通勤人群，突出轻便易携" '+(repeat?'required':''),true);
  openSheet(repeat?'为已有商品发起宣发':'新建经营目标',`<form id="create" data-request="${uid()}">
    ${repeat?brief+'<div class="campaignReview"></div><details class="campaignEdit"><summary>编辑商品、库存、渠道、排期和工具</summary>':
      '<div class="split intro"><span>一次填写，自动派工</span>'+btn('example','填入示例','subbtn','power')+'</div>'+campaignPicker()}
    <div class="formgrid">
    ${repeat?'':field('title','经营目标',g.title,'maxlength="100" required placeholder="例如 本周推广新品"',true)+brief}
    ${field('product','商品名称',g.product,'maxlength="80" required')}
    ${field('audience','目标人群',g.audience,'maxlength="150"')}
    <label class="field span">商品卖点<textarea name="selling_points" rows="2" maxlength="1000" placeholder="仅填写已核实的商品信息">${esc(g.selling_points)}</textarea></label>
    ${amount('price','标价（元）',g.price_cents/100||'',1000000,'0.01',0.01)}
    ${amount('cost','单件综合成本（元）',g.cost_cents==null?'':g.cost_cents/100)}
    ${amount('stock','现有库存（件）',g.stock??0,1000000,'1')}
    ${amount('reserved','已预留（件）',g.reserved??0,1000000,'1')}
    ${amount('margin','毛利底线（%）',g.margin_pct??25,90,'1')}
    ${amount('budget','经营预算（元，仅记录）',g.budget_cents/100||0,1000000000)}
    </div>
    <details ${g.qty?'open':''}><summary>客户询价（选填）</summary><div class="formgrid">
      ${amount('qty','客户需求（件）',g.qty??0,1000000,'1')}
      ${amount('offer','出价（元，0 代表未出价）',g.offer_cents/100||0)}
    </div></details>
    <div class="split"><h3>宣发渠道</h3>${btn('all','全选或清空','subbtn')}</div>
    <div class="platforms">${platforms.map(p=>`<label><input type="checkbox" name="platforms" value="${esc(p)}" ${selectedPlatforms.includes(p)?'checked':''}>${esc(p)}</label>`).join('')}</div>
    <div class="formgrid">
      ${field('start','首条排期（默认现在）','','type="datetime-local" max="2099-12-31T23:59"')}
      ${amount('interval','渠道间隔（分钟）',g.interval_min??60,10080,'1')}
    </div>
    ${modelOption}${fleetChoices()}
    ${repeat?'</details>':''}${publishOptions(platforms)}
    <p class="hint">${snapshot.paused?'当前全局暂停，创建后等待恢复。':''}${repeat?'请核对沿用的资料和库存。':''}默认仅交付内容。公开商品资料和宣发重点可发给已授权的设备与模型，外部 AI 可能计费。模板按商品资料生成。</p>
    <button class="btn primary block" type="submit">${icon('play',17)}创建并派工</button>
    </form>`,true);
  if(repeat){
    const form=sheet.querySelector('#create');
    smartTools(form);
    showCampaignReview(form);
    form.querySelector('.campaignEdit').addEventListener('toggle',()=>showCampaignReview(form));
    form.elements.campaign_brief.focus();
  }
}
async function submitGoal(form){
  sheet.querySelector('.error').textContent='';
  const data=new FormData(form);
  const brief=data.get('campaign_brief').trim();
  if(!data.has('title')&&!brief)return warn('请填写本次宣发重点。');
  const config={
    title:data.has('title')?data.get('title').trim():Array.from(brief).slice(0,100).join(''),
    product:data.get('product').trim(),audience:data.get('audience').trim(),selling_points:data.get('selling_points').trim(),
    price_cents:cents(data.get('price')),cost_cents:cents(data.get('cost')),stock:+data.get('stock'),reserved:+data.get('reserved'),
    qty:+data.get('qty'),offer_cents:cents(data.get('offer')),margin_pct:+data.get('margin'),budget_cents:cents(data.get('budget')),
    platforms:data.getAll('platforms'),start_at:data.get('start')?Math.floor(new Date(data.get('start')).getTime()/1000):0,
    node_copy:data.has('node_copy'),creative:data.get('creative')||'',interval_min:+data.get('interval'),auto_publish:data.has('auto_publish'),use_models:data.has('use_models'),request_id:form.dataset.request
  };
  if(brief)config.campaign_brief=brief;
  if(!config.platforms.length)return warn('请选择至少一个宣发渠道。');
  if(config.reserved>config.stock)return warn('预留量不能大于库存。');
  if(config.auto_publish){
    config.publish_target=data.get('auto_publish');
    if(config.publish_target!==snapshot.publish_target)return warn('账号配置已变更，请重新打开表单。');
    config.publish_platforms=data.getAll('publish_platforms');
    if(!config.publish_platforms.length)return warn('请勾选至少一个实发渠道，或关闭自动发布。');
    if(config.publish_platforms.some(p=>!config.platforms.includes(p)||!snapshot.publishable.includes(p)))return warn('渠道配置已变更，请重新打开表单。');
    if(config.creative&&!config.publish_platforms.every(mediaChannel))return warn('带素材实发仅支持 Telegram 和 Mastodon。');
    const now=Math.floor(Date.now()/1000);
    const first=Math.max(now,config.start_at);
    const cutoff=data.get('publish_until');
    if(snapshot.referral_simulation&&!cutoff)return warn('本地模拟发布需要填写截止时间。');
    if(cutoff){
      const until=new Date(cutoff).getTime()/1000;
      if(!Number.isSafeInteger(until)||until<=0||until>4102444800||localDateTime(until)!==cutoff)
        return warn('请检查实发截止时间是否为有效的本地时间。');
      if(until<=first+(config.publish_platforms.length-1)*config.interval_min*60)
        return warn('实发截止时间须晚于现在和最后一个实发渠道的排期。');
      config.publish_until=until;
    }
    const destinations=config.publish_platforms.map((p,i)=>{
      const time=first+i*config.interval_min*60;
      return [p,snapshot.publish_scopes[p],time===now?'现在':clock(time)].filter(Boolean).join(' · ');
    });
    const drafts=draftChannels(config);
    if(!confirm([`确认授权账号 ${config.publish_target.split('#')[0]} 发布「${config.product}」？`,
      publishLabel()+'排期（预计）',...destinations,drafts.length?'仅草稿 · '+drafts.join('、'):'',
      cutoff?publishLabel()+'截止 · '+cutoffText(config)+'（本地时间）。到时停止提交，已提交的请求仍可能完成。':'未设实发截止时间。',
      config.creative?'素材制作结束后不再单独审图。':'',snapshot.referral_simulation?'仅提交至本机模拟博客。':'通过质检后将自动发出，已提交的操作无法撤回。'
    ].filter(Boolean).join('\n')))return;
  }
  const source=data.get('source');
  if(source?.size&&['poster','video'].includes(config.creative)){
    const button=form.querySelector('[type=submit]');
    if(button.disabled)return;
    button.disabled=true;
    try{
      if(!form.elements.source.dataset.key)form.elements.source.dataset.key=await uploadProduct(source);
      if(!form.isConnected||!sheet.open)return;
      config.source_id=form.elements.source.dataset.key;
    }catch(error){warn(error.message);return}
    finally{button.disabled=false}
  }
  act('goals',config,'目标已创建，任务已入队',true);
}
function simReceiptRows(j,goal){
  if(!snapshot.referral_simulation)return [];
  const when=t=>localDateTime(t).replace('T',' ');
  if(j.status==='published'&&j.sim_published_at){
    return [['回执核对',j.sim_recovered?'已只读核实':'已核实原回执'],['原始发布时间',when(j.sim_published_at)]];
  }
  if(j.status!=='unknown')return [];
  const check=j.receipt_check;
  if(!check)return [['回执核对','仅采信模拟发布桥，无法手工登记']];
  const {phase='lookup',status,attempts,limit,retry_at:retry}=check;
  const throttled=phase==='throttled';
  const labels={pending:throttled?'按服务要求等待':'自动核对中',
    paused:'已暂停',expired:'授权已截止',target_changed:'发布目标已变更',stopped:'已停止查询'};
  const rows=[['只读核对',labels[status]||'待核实'],['查询次数',attempts+' / '+limit]];
  if(status==='stopped'&&phase==='conflict'){
    rows.push(['原因','回执证据冲突或请求被拒绝'],['下一步','人工核对原稿与授权，禁止重发']);
  }else if(status==='stopped'&&phase==='unavailable'){
    rows.push(['原因','服务仍不可用，查询次数已用完'],['下一步','人工核对原发布记录，禁止重发']);
  }else if(status==='pending'&&attempts<limit&&retry>0){
    if(goal.publish_until&&retry>=goal.publish_until)rows.push(['下一步','复查时间超出授权期，保留待核']);
    else rows.push([throttled?'最早可查时间':'下次查询',when(retry)]);
  }
  return rows;
}
function jobFacts(j,goal){
  const rows=[['执行节点',j.worker||'尚未分配'],['模型或方法',j.model||'—'],['执行次数',j.attempts],['更新时间',clock(j.updated_at)]];
  if(j.kind==='content')rows.push(['交付方式',deliveryMode(goal,j.platform)]);
  if(j.draft&&j.due_at)rows.push([goal.auto_publish?'排期':'建议排期',clock(j.due_at)]);
  if(liveChannels(goal).includes(j.platform))rows.push(...cutoffRows(goal));
  rows.push(...simReceiptRows(j,goal));
  if(j.receipt)rows.push(['回执',j.receipt]);
  return `<div class="split"><b>${esc(goal.title)}</b>${statusTag(j)}</div>
    <p class="hint">${esc(j.detail)}</p>${dataRows(rows)}`;
}
// Only the read-only portion of a simulated publication follows polling.
// Do not rebuild a draft or a normal owner's receipt form while they type.
function refreshSimReceipt(){
  const facts=sheet.querySelector('[data-sim-job]');
  if(!facts&&!(snapshot.referral_simulation&&sheet.querySelector('#resolve')))return;
  const j=facts&&snapshot.referral_simulation&&snapshot.jobs.find(t=>t.id===facts.dataset.simJob);
  const goal=j&&snapshot.goals.find(g=>g.id===j.goal_id&&g.id===facts.dataset.goal);
  if(!goal){sheet.close();sheet.replaceChildren();return}
  const html=jobFacts(j,goal);
  if(facts.innerHTML!==html)facts.innerHTML=html;
}
function jobSheet(id){
  const j=snapshot.jobs.find(t=>t.id===id);
  if(!j)return;
  const goal=snapshot.goals.find(g=>g.id===j.goal_id);
  const draft=j.draft;
  const editable=!!draft&&['blocked','ready'].includes(j.status);
  const receipt=j.status==='unknown'&&!snapshot.referral_simulation?`<form id="resolve" data-id="${esc(id)}"><p class="warning">请先到平台核对。结果未知时不会自动重发。仅在确认已发布后登记回执。</p>
    ${field('receipt','已核对的平台回执编号','','required maxlength="180"')}
    <button type="submit" class="btn block">确认已发布并登记回执</button></form>`:'';
  const box=draft?`<form id="draft" data-id="${esc(id)}">
    <fieldset ${editable?'':'disabled'}>
    ${field('title','标题',draft.title,'required')}
    ${field('kind','类型',draft.kind,'required maxlength="48"')}
    <label class="field">正文<textarea name="body" rows="7" required>${esc(draft.body)}</textarea></label>
    <label class="field">素材要求<textarea name="asset" rows="3" required>${esc(draft.asset)}</textarea></label></fieldset>
    <div class="actions">${btn('copy','复制标题与正文','btn','copy')}
      ${editable?'<button type="submit" class="btn primary">保存并复验</button>':''}</div></form>`:'';
  const watch=snapshot.referral_simulation&&['publishing','unknown','published'].includes(j.status);
  const facts=jobFacts(j,goal);
  openSheet(taskName(j),`${watch?`<div data-sim-job="${esc(id)}" data-goal="${esc(goal.id)}" aria-live="polite">${facts}</div>`:facts}
    ${receipt}${box}${!goal.order&&j.kind!=='content'?btn('stock','更新库存','btn block primary','box',goal.id):!draft&&alertJob(j)?btn('clone','沿用资料新建目标','btn block','copy',goal.id):''}`);
}
function editStock(id){
  const g=snapshot.goals.find(item=>item.id===id);
  if(!g||g.order)return warn('此目标已不可修改库存。');
  openSheet('更新库存',`<form id="stock" data-id="${esc(id)}"><b>${esc(g.product)}</b>
    <div class="formgrid">${amount('stock','现有库存（件）',g.stock,1000000,'1')}${amount('reserved','已预留（件）',g.reserved,1000000,'1')}</div>
    <p class="hint">仅更新此目标的库存记录，系统会自动复核库存与报价。${g.publish_expired?'实发已截止，补货不会恢复发布。':g.auto_publish?'核对通过后，'+esc(liveChannels(g).join('、'))+' 的待发布内容将在授权期内按排期发出。':''}</p>
    <button type="submit" class="btn primary block">更新并复核</button></form>`);
}
function showOrder(action){
  const g=getGoal();
  const order=g.order;
  const left=order?(order.total_cents-order.paid_cents)/100:0;
  const text=action==='confirm'?'客户已接受 '+money(quotePrice(g))+' × '+fmt(g.qty)+' 件的报价，确认登记 '+money(quotePrice(g)*g.qty)+' 的本地订单？':
    action==='collect'?'当前待收款 '+money(left*100)+'，请核对实际到账金额。':'请确认货物已经发出。此操作仅记录发货状态。';
  openSheet(({confirm:'登记本地订单',collect:'登记回款',ship:'登记发货'})[action],
    `<form id="order" data-id="${esc(g.id)}" data-order="${action}" data-request="${uid()}"><b>${esc(g.product)}</b><p>${text}</p>
    ${action==='collect'?amount('amount','本次实收（元）','',left,'0.01',0.01):''}
    <p class="hint">只记录已发生的业务，不会向客户发送消息或触发支付。</p><button type="submit" class="btn primary block">确认登记</button></form>`);
}
function exportDrafts(){
  const g=getGoal();
  const text=getJobs().filter(j=>j.draft).map(j=>{
    const d=j.draft;
    const header=[j.platform,deliveryMode(g,j.platform),statuses[j.status]?.[0]||'未知状态',j.due_at&&clock(j.due_at)].filter(Boolean).join(' · ');
    return [header,d.kind,d.title,d.body,'素材要求　'+d.asset,j.receipt?'回执　'+j.receipt:''].join('\n\n');
  }).join('\n────────────\n\n');
  saveText(g.product,text);
}
function saveText(name,text){
  const url=URL.createObjectURL(new Blob(['\uFEFF'+text],{type:'text/plain;charset=utf-8'}));
  const link=document.createElement('a');link.download='QCOPC-'+name.slice(0,64).replace(/[^\u4e00-\u9fffa-z0-9-]/gi,'_')+'.txt';
  link.href=url;document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(url),30000);
}
async function copyDraft(el){
  const f=sheet.querySelector('#draft');
  const text=f.elements.title.value+'\n\n'+f.elements.body.value;
  copyText(text,el,f);
}
async function copyText(text,el,f){
  try{await navigator.clipboard.writeText(text);el.textContent='已复制'}
  catch{
    const area=document.createElement('textarea');area.value=text;area.readOnly=true;f.append(area);area.select();
    if(document.execCommand('copy')){area.remove();el.textContent='已复制'}
    else warn('请选中下方文字，手动复制。');
  }
}
document.addEventListener('submit',event=>{
  event.preventDefault();
  const f=event.target;
  const form=new FormData(f);
  if(changing)return;
  switch(f.id){
    case 'login':
      token=form.get('token').trim();
      try{sessionStorage.setItem('qcopcToken',token)}catch{}
      refresh(true);break;
    case 'assignment':{
      const title=form.get('title').trim(),brief=form.get('brief').trim();
      if(!title||!brief)return warn('请填写标题和任务要求。');
      if(!form.has('consent')||!snapshot.models.length||f.dataset.models!==JSON.stringify(snapshot.models))return warn('请核对模型配置并重新授权。');
      act('assignments',{title,brief,kind:form.get('kind'),request_id:f.dataset.request},'已加入委派队列');break;
    }
    case 'create':submitGoal(f);break;
    case 'inviteNode':generateInvite(f);break;
    case 'stock':{
      const stock=+form.get('stock'), reserved=+form.get('reserved');
      if(reserved>stock)return warn('预留量不能大于库存。');
      act('goals/'+idPath(f.dataset.id)+'/stock',{stock,reserved},'库存已更新，等待复核');break;
    }
    case 'order':
      act('goals/'+idPath(f.dataset.id)+'/order',{action:f.dataset.order,amount_cents:cents(form.get('amount')||0),request_id:f.dataset.request},'已登记');break;
    case 'draft':{
      const job=snapshot.jobs.find(j=>j.id===f.dataset.id);
      if(!job||!['blocked','ready'].includes(job.status)){warn('任务状态已变化，请重新查看。');return}
      const g=snapshot.goals.find(g=>g.id===job.goal_id);
      if(!g.publish_expired&&liveChannels(g).includes(job.platform)&&!confirm('复验通过后会在授权期内按排期自动发布到'+job.platform+'。是否继续？'))return;
      act('jobs/'+idPath(job.id)+'/draft',Object.fromEntries(form.entries()),'已提交复验');break;
    }
    case 'resolve':
      if(snapshot.referral_simulation)return;
      if(confirm('确认平台已成功发布，且回执属于这项任务？'))act('jobs/'+idPath(f.dataset.id)+'/resolve',{receipt:form.get('receipt').trim()},'回执已登记');break;
  }
});
document.addEventListener('change',event=>{
  if(event.target.id==='goal-picker'){selected=event.target.value;jobFilter='all';render()}
  const {form,name}=event.target;
  if(form?.id==='create'&&['auto_publish','platforms','publish_platforms','creative'].includes(name)){
    updatePublishOptions(form,name==='auto_publish');
  }
});
document.addEventListener('click',event=>{
  const el=event.target.closest('[data-action]');
  if(!el||el.disabled||changing)return;
  const {action,id}=el.dataset;
  switch(action){
    case 'close':sheet.close();break;
    case 'more':openSheet('更多',`<div class="navlist">${Object.keys(pages).map(k=>navLink(k)).join('')}${token?btn('logout','断开登录','sideinfo','logout'):''}</div>`);break;
    case 'logout':forget();break;
    case 'reload':refresh(true);break;
    case 'emergency':{
      const status=$('#stopResult');
      el.disabled=true;
      request('emergency-pause',{}).then(data=>{
        if(data?.paused!==true)throw Error('急停结果不明，请核实主机状态。');
        status.textContent='主机已确认暂停新派工。';
      }).catch(e=>{status.textContent=e.message;el.disabled=false});
      break;
    }
    case 'sync':case 'retry':refresh();break;
    case 'page':go(id);break;
    case 'inbox':window.openInbox();break;
    case 'delegate':newAssignment();break;
    case 'work':showAssignment(id);break;
    case 'daily':dailyReport();break;
    case 'workPause':case 'workRetry':case 'workCopy':case 'workExport':{
      const a=snapshot.assignments.find(v=>v.id===id);
      if(!a)return warn('委派记录已更新，请重新打开。');
      const url='assignments/'+idPath(id);
      if(action==='workPause'&&workActive(a)){
        act(url+'/pause',{paused:!a.paused},a.paused?'已恢复委派':'已暂停后续步骤，在途请求无法撤回');
      }else if(action==='workRetry'&&a.stage==='blocked'&&snapshot.models.length){
        if(confirm('确认将标题、任务要求及已有工作内容再次交给配置的模型处理？'))act(url+'/retry',{},'委派已重新排队');
      }else if(a.result&&action==='workCopy')copyText(a.result,el,sheet.querySelector('[data-assignment]'));
      else if(a.result&&action==='workExport')saveText(a.title,a.result);
      break;
    }
    case 'new':createForm();break;
    case 'reuseCampaign':{
      const previous=snapshot.goals.find(g=>g.id===el.form.querySelector('.campaignReuse select').value);
      if(previous)createForm({...previous,qty:0,offer_cents:0,budget_cents:0},true);
      break;
    }
    case 'example':createForm(demoGoal());break;
    case 'demo':act('goals',demoGoal(),'示例目标已创建，使用本地模板',true);break;
    case 'clone':createForm(snapshot.goals.find(g=>g.id===id));break;
    case 'all':{
      const boxes=[...sheet.querySelectorAll('[name=platforms]')],value=boxes.some(b=>!b.checked);
      boxes.forEach(b=>b.checked=value);
      boxes[0]?.dispatchEvent(new Event('change',{bubbles:true}));break;
    }
    case 'pause':act('pause',{paused:!snapshot.paused},snapshot.paused?'调度已恢复':'已暂停新任务，在途操作无法撤回');break;
    case 'toggleGoal':{
      const g=snapshot.goals.find(g=>g.id===id);
      act('goals/'+idPath(id)+'/pause',{paused:!g.paused},g.paused?'已恢复此目标':'已暂停此目标，在途操作无法撤回');break;
    }
    case 'filter':jobFilter=id;render();break;
    case 'goals':openSheet('全部经营目标',goalRows(),true);break;
    case 'switch':selected=id;jobFilter='all';go('agent');break;
    case 'alerts':openSheet('全部待处理任务','<div data-alert-list>'+alertRows()+'</div>',true);break;
    case 'job':jobSheet(id);break;
    case 'stock':editStock(id);break;
    case 'copy':copyDraft(el);break;
    case 'confirm':case 'ship':case 'collect':showOrder(action);break;
    case 'export':exportDrafts();break;
  }
});
document.addEventListener('click',event=>{if(event.target.closest('#sheet a[href]'))sheet.close()});
document.addEventListener('visibilitychange',()=>{if(!document.hidden) refresh()});
refresh();setInterval(()=>{if(!document.hidden)refresh()},2000);
