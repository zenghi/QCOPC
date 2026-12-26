'use strict';

const $=s=>document.querySelector(s);
const dialog=$('dialog');
let token='', page=0, epoch=0, recipient=null, draftId='', timer;
function note(message){
  clearTimeout(timer);
  $('#notice').textContent=message;
  timer=setTimeout(()=>$('#notice').textContent='',6500);
}
function disconnect(){
  epoch++;token='';page=0;
  dialog.close();
  $('#write').reset();
  $('#login').reset();
  $('#panel').hidden=$('#logout').hidden=true;
  $('#login').hidden=false;
  $('#list').replaceChildren();
  $('#target').textContent=$('#status').textContent='';
  recipient=null;
}
async function api(path,json){
  const ticket=epoch;
  let res;
  try{
    res=await fetch(path,{method:json?'POST':'GET',body:json?JSON.stringify(json):undefined,
      credentials:'omit',redirect:'error',cache:'no-store',
      headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'}});
  }catch{throw Error('连接中断。如已提交操作，请先核对平台记录。')}
  if(ticket!==epoch)throw Error('访问已结束。');
  if(res.status===401||res.status===404){
    disconnect();throw Error('请核对收件箱专用令牌和服务端配置。');
  }
  if(res.status===400)throw Error('请检查长度、内容格式和隐私信息。');
  if(res.status===409)throw Error('操作已提交或正在进行，请先刷新记录并核实。');
  if(!res.ok)throw Error('未取得确认回执，请到平台核实。');
  return res.json();
}
function node(tag,value,cls){
  const el=document.createElement(tag);
  if(value!=null)el.textContent=value;
  if(cls)el.className=cls;
  return el;
}
function render(data){
  $('#panel').hidden=$('#logout').hidden=false;
  $('#login').hidden=true;
  $('#compose').hidden=!data.wechat;
  const sync=data.last_sync;
  const failures=['Telegram','Mastodon'].filter(k=>sync?.[k]?.failed);
  const status=[data.interval?'每 '+data.interval+' 秒自动同步':'手动同步',
    data.auto_reply?'Telegram 私信关键词回复开启':'自动回复关闭',
    sync?.at?'最近同步 '+new Date(sync.at*1000).toLocaleString():'尚未同步',
    failures.length?failures.join('、')+' 同步失败，请核对平台授权':''];
  $('#status').textContent=status.filter(Boolean).join('　·　');
  $('#status').className=failures.length?'warn':'';
  const list=$('#list');
  list.replaceChildren();
  if(!data.items.length)list.append(node('p',page?'已到最后一页。':'尚无消息。点击「立即同步」获取平台消息。','card'));
  for(const m of data.items){
    const card=node('article',null,'card'),head=node('div',null,'top');
    head.append(node('strong',m.sender),node('span',m.platform+' · '+m.kind,'tag'));
    card.append(head,node('p',m.text,'body'));
    const bottom=node('div',null,'top');
    bottom.append(node('p',new Date(m.sent_at*1000).toLocaleString()));
    if(m.reply_status==='open'){
      const button=node('button','回复');
      button.addEventListener('click',()=>write(m));
      bottom.append(button);
    }else{
      bottom.append(m.receipt?node('p','已回复 · '+m.receipt):node('p','回执待核实，不再发送','warn'));
    }
    card.append(bottom);list.append(card);
  }
  $('#prev').disabled=!page;
  $('#next').disabled=data.items.length<50;
}
async function refresh(){
  try{render(await api('/inbox?page='+page))}catch(e){note(e.message)}
}
function write(m){
  recipient=m;
  draftId=crypto.randomUUID();
  $('#write').reset();
  $('#feedback').textContent='';
  $('#subject').hidden=$('#subject input').disabled=!!m;
  $('textarea').maxLength=m?500:8000;
  $('h2').textContent=m?'回复消息':'公众号草稿';
  $('#target').textContent=m?m.platform+' · '+m.sender:'只创建一篇草稿，使用服务端配置的封面，不会正式发布。';
  $('#explain').textContent=!m?'按换行分段，仅接收纯文本。':
    (m.platform==='Mastodon'?'以仅提及对象可见的方式回复。':m.kind==='讨论组'?'回复会显示在原讨论组。':'回复将发送到原私聊。')+'每条消息只能回复一次。';
  $('#send').textContent=m?'确认发送回复':'保存到公众号草稿箱';
  dialog.showModal();
}
$('#write').addEventListener('submit',async e=>{
  e.preventDefault();
  $('#send').disabled=$('#close').disabled=true;
  try{
    if(recipient){
      await api('/inbox/'+encodeURIComponent(recipient.id)+'/reply',{text:$('textarea').value});
      note('回复已发送。');
    }else{
      const r=await api('/wechat/drafts',{request_id:draftId,title:$('#subject input').value,content:$('textarea').value});
      note('已保存草稿，未发布。草稿 ID '+r.media_id);
    }
    dialog.close();await refresh();
  }catch(e){if(dialog.open)$('#feedback').textContent=e.message;else note(e.message)}
  finally{$('#send').disabled=$('#close').disabled=false}
});
$('#login').addEventListener('submit',async e=>{
  e.preventDefault();
  token=$('#login input').value.trim();
  $('#login').reset();
  await refresh();
});
$('#sync').onclick=async()=>{
  $('#sync').disabled=true;
  try{await api('/sync',{});page=0;await refresh()}catch(e){note(e.message)}
  finally{$('#sync').disabled=false}
};
$('#logout').onclick=disconnect;
$('#compose').onclick=()=>write(null);
$('#close').onclick=()=>dialog.close();
dialog.addEventListener('cancel',e=>{if($('#send').disabled)e.preventDefault()});
$('#refresh').onclick=refresh;
$('#prev').onclick=()=>{page--;refresh()};
$('#next').onclick=()=>{page++;refresh()};
setInterval(()=>{if(token&&!dialog.open&&!document.hidden&&!$('#sync').disabled)refresh()},30000);
