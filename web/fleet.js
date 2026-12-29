'use strict';
const fleetLabels={copy:'AI 文案',illustrate:'AI 配图',poster:'商品海报',video:'竖屏短片'};
const fleetTitle=t=>fleetLabels[t.cap]||t.cap;
const fleetException=t=>t.state==='blocked'||t.waiting;
const fleetIssueLabel=t=>t.waiting?'等候节点':'待处理';
const fleetClosed=t=>t.state==='done'||t.state==='fallback';
const mediaChannel=p=>['Telegram','Mastodon'].includes(p);
function canMatchMedia(form){
  const data=new FormData(form);
  if(!data.has('auto_publish'))return true;
  const channels=data.getAll('platforms');
  const live=data.getAll('publish_platforms').filter(p=>channels.includes(p));
  return live.length?live.every(mediaChannel):channels.some(p=>snapshot.publishable.includes(p)&&mediaChannel(p));
}
// Use only capabilities the host considers usable. A busy machine can still
// take queued work after it finishes. The coordinator always picks the node.
function smartTools(form){
  const active=new Set();
  for(const n of snapshot.fleet.nodes){
    if(!n.online||n.score.disabled||(n.daily_limit&&n.today>=n.daily_limit))continue;
    for(const cap of n.active_caps){
      const tool=n.score.tools?.[cap];
      if(!tool?.disabled&&!tool?.cooling)active.add(cap);
    }
  }
  const {node_copy,creative,use_models}=form.elements;
  const copy=node_copy&&active.has('copy');
  if(node_copy)node_copy.checked=!!copy;
  if(copy&&use_models)use_models.checked=false;
  const mediaAllowed=canMatchMedia(form);
  if(creative){
    creative.value=mediaAllowed?['poster','video'].find(cap=>active.has(cap)&&
      Array.from(creative.options).some(o=>o.value===cap))||'':'';
    creative.dispatchEvent(new Event('change',{bubbles:true}));
    if(creative.value&&!form.elements.source?.files.length)creative.dataset.matched='1';
  }
  const status=form.querySelector('.fleetMatch');
  if(status)status.textContent=[copy?'节点 AI 文案':use_models?.checked?'主机模型':'主机模板',
    creative?.value?fleetLabels[creative.value]:mediaAllowed?'仅文案':'所选实发渠道仅支持文案'].join(' · ');
}
function fleetChoices(){
  const caps=new Set(snapshot.fleet.nodes.flatMap(n=>n.capabilities));
  const available=['poster','video'].filter(k=>caps.has(k));
  if(!caps.has('copy')&&!available.length)return '';
  const formats=available.flatMap(c=>{
    const label=fleetLabels[c];
    return '<option value="'+c+'">'+label+' · 商品图或排版</option>'+(caps.has('illustrate')?'<option value="ai_'+c+'">'+label+' · AI 背景</option>':'');
  }).join('');
  return '<fieldset class="fleetOptions"><legend>多机协作</legend>'+
    '<div class="split fleetSuggest">'+btn('smartTools','匹配在线工具','subbtn','power')+
    '<small class="fleetMatch" role="status"></small></div>'+
    (caps.has('copy')?'<label class="check"><input type="checkbox" name="node_copy">交给节点上的 AI 撰写文案</label>':'')+
    (available.length?'<label class="field">自动制作素材<select name="creative"><option value="">仅文案</option>'+formats+'</select></label><label class="field fleetUpload" hidden>添加商品实拍（选填）<input type="file" accept="image/png,image/jpeg,image/webp" name="source"></label>':'')+
    '<p class="hint">按能力自动选机。节点可收到公开商品资料和选用的图片。外部 AI 可能计费。带素材实发仅支持 Telegram 和 Mastodon。</p></fieldset>';
}
document.addEventListener('change',event=>{
  const form=event.target.form;
  if(form?.id!=='create')return;
  const input=event.target;
  if(['creative','node_copy','use_models','platforms','auto_publish'].includes(input.name)){
    const status=form.querySelector('.fleetMatch');
    if(status)status.textContent='';
  }
  if(input.name==='source')delete input.dataset.key;
  const {creative}=form.elements;
  if(creative&&['creative','source'].includes(input.name))delete creative.dataset.matched;
  // Only drop automatically selected media. A manual selection or attached
  // product photo still needs an explicit choice from the owner.
  if(['auto_publish','platforms'].includes(input.name)&&creative?.dataset.matched&&!canMatchMedia(form)){
    creative.value='';
    creative.dispatchEvent(new Event('change',{bubbles:true}));
    form.querySelector('.fleetMatch').textContent='所选实发渠道仅支持文案';
    if(form.querySelector('.campaignReview'))showCampaignReview(form);
  }
  if(input.name==='creative'){
    const box=form.querySelector('.fleetUpload');
    if(box)box.hidden=!['poster','video'].includes(input.value);
  }
  if(input.name==='node_copy'&&input.checked&&form.elements.use_models)form.elements.use_models.checked=false;
  if(input.name==='use_models'&&input.checked&&form.elements.node_copy)form.elements.node_copy.checked=false;
});
async function uploadProduct(file){
  if(file.size>12*1024*1024||!['image/png','image/jpeg','image/webp'].includes(file.type))throw Error('请选择不超过 12 MB 的 PNG、JPEG 或 WebP 图片。');
  const image=await createImageBitmap(file);
  try{
    const canvas=document.createElement('canvas'),ctx=canvas.getContext('2d');
    let ratio=Math.min(1,1200/Math.max(image.width,image.height));
    for(let step=0;step<5;step++,ratio*=.8){
      canvas.width=Math.round(ratio*image.width);canvas.height=Math.round(ratio*image.height);
      if(Math.min(canvas.width,canvas.height)<64)break;
      ctx.drawImage(image,0,0,canvas.width,canvas.height);
      const b64=canvas.toDataURL('image/png').split(',')[1];
      if(b64.length<2796200)return (await request('fleet/upload',{data_base64:b64})).id;
    }
    throw Error('请换一张清晰、长宽均不少于 64 像素的图片。');
  }finally{image.close()}
}

function productionRows(rows){
  return rows.map(t=>{
    const goal=snapshot.goals.find(g=>g.id===t.goal);
    const job=snapshot.jobs.find(j=>j.id===t.job);
    const state=fleetException(t)?stamp(fleetIssueLabel(t),'amber'):fleetClosed(t)?stamp(t.state==='done'?'已交付':'已回退','mint'):stamp(t.state==='running'?'执行中':'排队','blue');
    const control=t.asset?btn('previewAsset','查看素材','btn small','media',t.id):t.state==='blocked'?btn('retryAsset','重试','btn small','play',t.id):'';
    return '<div class="fleetRow" data-id="'+esc(t.id)+'"><div><b>'+esc(fleetTitle(t))+(job?' · '+esc(job.platform):'')+'</b><p>'+esc(goal?.title)+'　'+esc(t.detail)+'</p></div><div class="fleetSide"><small>'+esc(t.node||'待分配')+'</small>'+state+control+'</div></div>';
  }).join('');
}
function productionPanel(g){
  const rows=snapshot.fleet.tasks.filter(w=>w.goal===g.id);
  return rows.length?section('制作进度','computer',productionRows(rows),btn('page','设备与云 '+icon('right',16),'subbtn','','devices')):'';
}
function inviteNode(){
  if(!snapshot.fleet.pairing)return;
  const local=/^(localhost|127\.\d+\.\d+\.\d+|\[::1\])$/.test(location.hostname);
  const secure=location.protocol==='https:'||local;
  // Users often issue several codes before visiting each computer. A fresh
  // name avoids invalidating a still-outstanding invite for the same name.
  const suggested='电脑-'+uid().slice(0,6).toUpperCase();
  const options=Object.entries(fleetLabels).map(([cap,label])=>
    '<label><input type="checkbox" name="capabilities" value="'+cap+'" checked>'+label+'</label>').join('');
  openSheet('接入电脑',`<form id="inviteNode" autocomplete="off">
    <p>每台电脑使用独立接入码。连接后自动检测获准使用的工具和模型。</p>
    ${local?'<p class="warning">当前地址只能连接本机。接入其他电脑时，请先用它能访问的 HTTPS 地址打开工作台。</p>':''}
    ${!secure?'<p class="warning">当前连接未加密，请改用 HTTPS 地址生成接入码。</p>':''}
    <div class="formgrid">
      ${field('name','设备名称',suggested,'maxlength="40" required')}
      ${field('daily_limit','每日派工上限','','type="number" inputmode="numeric" min="1" max="4294967295" placeholder="不限"')}
    </div>
    <fieldset class="fleetGrants"><legend>允许这台电脑使用</legend>
      <div class="platforms">${options}</div>
    </fieldset>
    <p class="hint">只接入受信任的电脑。它可能收到公开商品资料和选用的图片。外部 AI 可能计费。同名新码会让旧码失效。</p>
    <button class="btn primary block" type="submit" ${secure?'':'disabled'}>${icon('shield',18)}生成一次性接入码</button>
  </form>`);
}
async function generateInvite(form){
  const data=new FormData(form), name=data.get('name').trim(), capabilities=data.getAll('capabilities');
  if(!name||!capabilities.length)return warn('请填写设备名称并选择至少一项能力。');
  if(offline)return warn('请在恢复连接后再接入电脑。');
  const button=form.querySelector('[type=submit]');
  if(button.disabled)return;
  button.disabled=true;
  const epoch=requestEpoch;
  try{
    const invite=await request('fleet/invite',{name,capabilities,daily_limit:Number(data.get('daily_limit'))||null});
    if(!form.isConnected||!sheet.open||requestEpoch!==epoch)return;
    // The secret only lives in this dialog until copied, paired or dismissed.
    // Never navigate to the invitation string or write it to browser storage.
    openSheet('连接 '+name,`<div class="fleetPass">
      <div class="split"><b>一次性接入码</b>${stamp('10 分钟内有效','amber')}</div>
      <p>仅交给这台电脑。使用后请清空剪贴板。</p>
      <textarea id="fleetCode" rows="4" aria-label="一次性接入码" readonly autocomplete="off" spellcheck="false"></textarea>
      ${btn('copyInvite','复制完整接入码','btn primary block','copy')}
      <ol><li>在新电脑解压运行包，准备好 Python 3.10 或更新版本。</li>
      <li>Windows 双击 <code>Start-Node.cmd</code>，macOS 双击 <code>Start-Node.command</code>。也可在运行包目录执行 <code>python3 node/qcopc_node.py --join</code>。</li>
      <li>按提示粘贴接入码并回车。输入时字符不显示，接入后保持程序运行。</li></ol>
      ${btn('close','返回设备列表','btn block')}
    </div>`);
    const code=sheet.querySelector('#fleetCode');
    code.value=location.origin+'#'+invite.code;
    code.dataset.device=name;
    const timer=setTimeout(()=>{
      if(code.isConnected){sheet.close();notify('接入码已过期，请重新生成。')}
    },600000);
    sheet.addEventListener('close',()=>{
      clearTimeout(timer);
      code.value='';
      if(code.isConnected)sheet.replaceChildren();
    },{once:true});
  }catch(error){
    if(form.isConnected&&sheet.open)warn(error.message);
  }finally{button.disabled=false}
}
function checkInvitation(){
  const code=sheet.querySelector('#fleetCode');
  if(code&&snapshot.fleet.nodes.some(n=>n.paired&&n.name===code.dataset.device)){
    sheet.close();
    notify(code.dataset.device+' 已接入');
  }
}
function fleetTools(n){
  const tags=[],issues=[];
  let available=false;
  const now=Date.now()/1000;
  for(const key of n.capabilities){
    const tool=n.score.tools?.[key],label=fleetLabels[key];
    const model=n.tools?.[key];
    const cooling=tool?.cooling??(tool?.cooldown>now);
    const status=tool?.disabled?'自动停用':cooling?'冷却中':'';
    if(!status){
      const active=n.active_caps.includes(key)&&n.online&&!n.score.disabled;
      available||=active;
      const tag=stamp(label,active?'blue':'quiet');
      tags.push(model?'<div class="fleetModel">'+tag+esc(model)+'</div>':tag);
      continue;
    }
    const restore=n.score.disabled?'':btn('enableTool','恢复','subbtn','play',n.name,
      'data-capability="'+esc(key)+'" aria-label="恢复'+esc(label)+'"');
    const detail=tool.streak?'连续失败 '+fmt(tool.streak)+' 次':'沿用升级前的冷却';
    issues.push('<div class="fleetIssue split"><div><b>'+esc(label)+' · '+status+
      '</b><small>'+detail+'</small>'+(model?'<small>'+esc(model)+'</small>':'')+'</div>'+restore+'</div>');
  }
  if(n.standby_models?.length){
    tags.push('<div class="fleetModel"><small>备用文案模型 · '+n.standby_models.map(esc).join('、')+'</small></div>');
  }
  let mode;
  if(n.score.disabled)mode=stamp('已停用');
  else if(!n.online)mode=stamp('离线');
  else if(n.working)mode=stamp('正在制作','blue');
  else if(n.daily_limit&&n.today>=n.daily_limit)mode=stamp('今日额度用尽','amber');
  else if(!available)mode=stamp('暂无可用工具','amber');
  else if(issues.length)mode=stamp('部分停派','amber');
  else mode=stamp('可接单','mint');
  return {mode,rows:tags.join('')+issues.join('')};
}
function fleetPanel(){
  const fleet=snapshot.fleet;
  const invite=fleet.pairing?btn('inviteNode','接入电脑','btn primary small','plus'):'';
  if(!fleet.nodes.length&&!fleet.tasks.length)return section('多机制作','agent',
    '<p class="hint">'+(invite?'让 Agent 按在线工具和模型分配文案、配图、海报和短片。接入多台具备同一能力的电脑后，设备掉线时其他电脑可以接手。':
      '请在主机设置 QCO_TOKEN 后直接登录主机接入电脑，或配置 QCO_NODES。安装方法见运行包 docs/fleet.md。')+'</p>',invite);
  const nodes=fleet.nodes.map(n=>{
    const s=n.score;
    const {mode,rows}=fleetTools(n);
    return '<article class="fleetNode"><div class="split"><b>'+esc(n.name)+'</b>'+mode+'</div>'+
      '<div class="fleetTags">'+rows+'</div>'+
      '<div class="fleetPerf"><div>已验收<strong>'+fmt(s.accepted)+'</strong></div><div>失败或中断<strong>'+fmt(s.failed)+'</strong></div></div>'+
      (n.daily_limit?'<p class="hint">今日已派 '+fmt(n.today)+' / '+fmt(n.daily_limit)+' 次 · UTC</p>':'')+
      '<div class="split"><small>'+esc(n.working?fleetLabels[n.working]+' 进行中':n.last_seen?'最近在线 '+clock(n.last_seen,false):'等待连接')+'</small>'+
      btn(s.disabled?'enableNode':'disableNode',s.disabled?'启用整机':'停用整机','subbtn',s.disabled?'play':'pause',n.name)+'</div>'+
      (fleet.pairing&&n.paired?'<div class="split fleetPaired"><small>已配对</small>'+btn('revokeNode','解除配对','subbtn','logout',n.name)+'</div>':'')+'</article>';
  }).join('');
  const tasks=fleet.tasks.slice().sort((a,b)=>Number(fleetException(b))-Number(fleetException(a))||Number(fleetClosed(a))-Number(fleetClosed(b))||b.updated_at-a.updated_at);
  return section('制作节点','agent','<div class="fleetNodes">'+nodes+'</div><p class="hint">同一工具连续失败两次后冷却 60 秒，连续失败五次自动停用，其他工具继续接单。各工具共用整机额度。停用整机会撤销当前执行权。</p>',stamp(fleet.nodes.filter(n=>n.online).length+' 台在线','mint')+invite)+
    (tasks.length?section('制作任务','graph',productionRows(tasks.slice(0,30)),stamp('最近及异常 · '+Math.min(tasks.length,30)+' 项')):'');
}
async function viewAsset(id){
  const item=snapshot.fleet.tasks.find(t=>t.id===id&&t.asset);
  if(!item)return;
  const epoch=requestEpoch;
  const response=await fetch('/api/fleet/assets/'+idPath(id),{headers:token?{Authorization:'Bearer '+token}:{},redirect:'error',credentials:'omit',cache:'no-store'});
  if(!response.ok)throw Error('无法读取素材，请确认文件完整并检查授权。');
  const blob=await response.blob();
  if(requestEpoch!==epoch||!snapshot)return;
  const video=item.cap==='video';
  if(blob.type!==(video?'video/mp4':'image/png'))throw Error('素材类型不匹配');
  const url=URL.createObjectURL(blob);
  const media=video?'<video playsinline controls src="'+url+'"></video>':'<img alt="制作完成的图片" src="'+url+'">';
  openSheet(fleetTitle(item),'<div class="fleetPreview">'+media+'</div><div class="split"><span class="sub">'+esc(item.node)+' · '+fmt(Math.ceil(item.size/1024))+' KB</span><a class="btn primary" href="'+url+'" download="QCOPC-'+esc(item.id)+(video?'.mp4':'.png')+'">保存素材</a></div>');
  sheet.addEventListener('close',()=>URL.revokeObjectURL(url),{once:true});
}
document.addEventListener('click',event=>{
  const el=event.target.closest('[data-action]');
  if(!el||changing||el.disabled)return;
  const {action,id}=el.dataset;
  if(action==='inviteNode')inviteNode();
  if(action==='copyInvite')copyText(sheet.querySelector('#fleetCode').value,el,el.parentNode);
  if(action==='smartTools')smartTools(el.form);
  if(action==='revokeNode'&&confirm('解除与「'+id+'」的配对？当前执行权将被撤销，重新接入需要新的接入码。已发给工具的请求可能仍会计费。')){
    act('fleet/revoke/'+idPath(id),{},'已解除配对');
  }
  if(action==='previewAsset')viewAsset(id).catch(e=>warn(e.message));
  if(action==='retryAsset'){
    const task=snapshot.fleet.tasks.find(t=>t.id===id);
    const goal=snapshot.goals.find(g=>g.id===task?.goal);
    if(goal?.auto_publish){
      const effect=goal.publish_expired?'实发已截止，仅制作素材。':'完成后按原授权在有效期内自动发布。';
      if(!confirm('重新制作可能产生费用。'+effect+'是否继续？'))return;
    }
    act('fleet/retry/'+idPath(id),{},'制作任务已重新排队');
  }
  if(action==='enableTool'){
    const {capability}=el.dataset;
    act('fleet/nodes/'+idPath(id),{enabled:true,capability},fleetLabels[capability]+' 已恢复');
  }
  if(['enableNode','disableNode'].includes(action)){
    if(action==='disableNode'&&!confirm('停用 '+id+' 并撤销当前制作任务？已经发给工具的请求可能仍会计费。'))return;
    act('fleet/nodes/'+idPath(id),{enabled:action==='enableNode'},'节点状态已更新');
  }
});
