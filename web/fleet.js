'use strict';
const fleetLabels={copy:'AI 文案',illustrate:'AI 配图',poster:'商品海报',video:'竖屏短片'};
const fleetTitle=t=>fleetLabels[t.cap]||t.cap;
const fleetException=t=>t.state==='blocked'||t.waiting;
const fleetClosed=t=>t.state==='done'||t.state==='fallback';
function fleetChoices(){
  const caps=new Set(snapshot.fleet.nodes.flatMap(n=>n.capabilities));
  const available=['poster','video'].filter(k=>caps.has(k));
  if(!caps.size)return '';
  const formats=available.flatMap(c=>{
    const label=fleetLabels[c];
    return '<option value="'+c+'">'+label+' · 商品图或排版</option>'+(caps.has('illustrate')?'<option value="ai_'+c+'">'+label+' · AI 背景</option>':'');
  }).join('');
  return '<fieldset class="fleetOptions"><legend>多机协作</legend>'+
    (caps.has('copy')?'<label class="check"><input type="checkbox" name="node_copy">交给节点上的 AI 撰写文案</label>':'')+
    (available.length?'<label class="field">自动制作素材<select name="creative"><option value="">仅文案</option>'+formats+'</select></label><label class="field fleetUpload" hidden>添加商品实拍（选填）<input type="file" accept="image/png,image/jpeg,image/webp" name="source"></label>':'')+
    '<p class="hint">按能力自动选机。节点可收到公开商品资料和选用的图片。外部 AI 可能计费。带素材实发仅支持 Telegram 和 Mastodon。</p></fieldset>';
}
document.addEventListener('change',event=>{
  const form=event.target.form;
  if(form?.id!=='create')return;
  const input=event.target;
  if(input.name==='source')delete input.dataset.key;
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
    const state=fleetException(t)?stamp(t.waiting?'等候节点':'待处理','amber'):fleetClosed(t)?stamp(t.state==='done'?'已交付':'已回退','mint'):stamp(t.state==='running'?'执行中':'排队','blue');
    const control=t.asset?btn('previewAsset','查看素材','btn small','media',t.id):t.state==='blocked'?btn('retryAsset','重试','btn small','play',t.id):'';
    return '<div class="fleetRow"><div><b>'+esc(fleetTitle(t))+(job?' · '+esc(job.platform):'')+'</b><p>'+esc(goal?.title)+'　'+esc(t.detail)+'</p></div><div class="fleetSide"><small>'+esc(t.node||'待分配')+'</small>'+state+control+'</div></div>';
  }).join('');
}
function productionPanel(g){
  const rows=snapshot.fleet.tasks.filter(w=>w.goal===g.id);
  return rows.length?section('制作进度','computer',productionRows(rows),btn('page','设备与云 '+icon('right',16),'subbtn','','devices')):'';
}
function fleetTools(n){
  const tags=[],issues=[];
  let available=false;
  const now=Date.now()/1000;
  for(const key of n.capabilities){
    const tool=n.score.tools?.[key],label=fleetLabels[key];
    const cooling=tool?.cooling??(tool?.cooldown>now);
    const status=tool?.disabled?'自动停用':cooling?'冷却中':'';
    if(!status){
      const active=n.active_caps.includes(key)&&n.online&&!n.score.disabled;
      available||=active;
      tags.push(stamp(label,active?'blue':'quiet'));
      continue;
    }
    const restore=n.score.disabled?'':btn('enableTool','恢复','subbtn','play',n.name,
      'data-capability="'+esc(key)+'" aria-label="恢复'+esc(label)+'"');
    const detail=tool.streak?'连续失败 '+fmt(tool.streak)+' 次':'沿用升级前的冷却';
    issues.push('<div class="fleetIssue split"><div><b>'+esc(label)+' · '+status+
      '</b><small>'+detail+'</small></div>'+restore+'</div>');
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
  if(!fleet.nodes.length&&!fleet.tasks.length)return section('多机制作','agent','<p class="hint">在主机配置 QCO_NODES 后，可以把文案、配图、海报和短视频交给不同电脑自动完成。安装方法见运行包 docs/fleet.md。</p>');
  const nodes=fleet.nodes.map(n=>{
    const s=n.score;
    const {mode,rows}=fleetTools(n);
    return '<article class="fleetNode"><div class="split"><b>'+esc(n.name)+'</b>'+mode+'</div>'+
      '<div class="fleetTags">'+rows+'</div>'+
      '<div class="fleetPerf"><div>已验收<strong>'+fmt(s.accepted)+'</strong></div><div>失败或中断<strong>'+fmt(s.failed)+'</strong></div></div>'+
      (n.daily_limit?'<p class="hint">今日已派 '+fmt(n.today)+' / '+fmt(n.daily_limit)+' 次 · UTC</p>':'')+
      '<div class="split"><small>'+esc(n.working?fleetLabels[n.working]+' 进行中':n.last_seen?'最近在线 '+clock(n.last_seen,false):'等待连接')+'</small>'+
      btn(s.disabled?'enableNode':'disableNode',s.disabled?'启用整机':'停用整机','subbtn',s.disabled?'play':'pause',n.name)+'</div></article>';
  }).join('');
  const tasks=fleet.tasks.slice().sort((a,b)=>Number(fleetException(b))-Number(fleetException(a))||Number(fleetClosed(a))-Number(fleetClosed(b))||b.updated_at-a.updated_at);
  return section('制作节点','agent','<div class="fleetNodes">'+nodes+'</div><p class="hint">同一工具连续失败两次后冷却 60 秒，连续失败五次自动停用，其他工具继续接单。各工具共用整机额度。停用整机会撤销当前执行权。</p>',stamp(fleet.nodes.filter(n=>n.online).length+' 台在线','mint'))+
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
  if(action==='previewAsset')viewAsset(id).catch(e=>warn(e.message));
  if(action==='retryAsset'){
    const task=snapshot.fleet.tasks.find(t=>t.id===id);
    if(snapshot.goals.find(g=>g.id===task?.goal)?.auto_publish&&!confirm('重新制作可能产生费用，完成后将按原授权自动发布。是否继续？'))return;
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
