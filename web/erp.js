'use strict';

// This script is loaded before app.js. Read the shared snapshot only at render time.
let erpTab = 'items';
const erpButton = (action, text, id='', cls='btn small', symbol='') =>
  `<button type="button" data-erp="${action}" data-code="${esc(id)}" class="${cls}">${symbol?icon(symbol,16):''}${esc(text)}</button>`;
const erpNumber = prefix => prefix+'-'+uid().slice(0,10).toUpperCase();
const erpLine = line => esc(line.sku)+' × '+fmt(line.qty);
const erpRest = p => p.cancelled ? 0 : p.qty-p.received;
const erpSigned = n => (n>0?'+':'')+fmt(n);
const erpName = item => `<div class="erp-name"><b>${esc(item.name)}</b><small>${esc(item.sku)}</small></div>`;

function erpPage(){
  const data=snapshot.erp;
  if(!data)return empty('当前服务未提供共享库存。');
  const {items, orders, purchases, movements, suggestions}=data;
  const waiting=orders.filter(o=>o.status==='waiting').length;
  const ready=orders.filter(o=>o.status==='reserved').length;
  const shipping=purchases.filter(p=>erpRest(p)>0).length;
  const kpi=(tab,label,n,unit,tone='')=>erpButton('tab',label,tab,'erp-kpi '+tone)
    .replace('</button>',`<b>${fmt(n)}<small>${unit}</small></b></button>`);
  const summary=`<div class="erp-kpis">
    ${kpi('items','可用库存',items.reduce((n,i)=>n+i.available,0),'件')}
    ${kpi('orders','待齐料',waiting,'单',waiting?'erp-warn':'')}
    ${kpi('orders','待发货',ready,'单',ready?'erp-good':'')}
    ${kpi('purchases','在途采购',shipping,'单')}</div>
    <div class="toolbar erp-rehearsal">${erpButton('referrals','转介对账演练','','subbtn','wallet')}
      ${snapshot.referral_simulation===true?erpButton('autoReferrals','自动转介对账 · 模拟','','subbtn','graph'):''}
      <span class="sub">仅模拟，不计入库存或收入</span></div>`;
  const tabs=[['items','库存'],['orders','销售单'],['purchases','采购单'],['movements','流水']];
  const nav=`<div class="erp-tabs" role="group" aria-label="仓储视图">${tabs.map(([tab,label])=>
    `<button type="button" data-erp="tab" data-code="${tab}" aria-pressed="${tab===erpTab}">${label}</button>`).join('')}</div>`;
  const tools=erpButton('item','新增物料','','btn small','plus');
  if(!items.length) return `<div class="erp">${summary}
    ${section('建立共享库存','box',`<div class="erp-start">
      <p>先登记一个物料编码和期初库存。多个销售单共用这份库存，整单齐料后自动预留。</p>
      <div class="erp-steps">${[['01','物料建账','登记现存和安全库存'],['02','订单预留','不足时排队并计算缺口'],['03','采购与发货','到货补足后按单出库']].map(([n,a,b])=>
        `<div><small>${n}</small><b>${a}</b><p>${b}</p></div>`).join('')}</div>
      ${erpButton('item','新增物料','','btn primary','plus')}</div>`)}
    <p class="erp-note">可从已有经营目标套用订单数量。此处账本独立记账，目标中的库存快照不会自动转入。</p></div>`;

  const notices=suggestions.length && (erpTab==='items'||erpTab==='purchases')?
    section('采购建议','warning',suggestions.map(i=>`<div class="erp-row">
      ${erpName(i)}
      <div class="erp-info"><b class="erp-warn">建议补 ${fmt(i.suggested)} 件</b>
      <small>订单缺 ${fmt(i.shortage)} · 安全库存 ${fmt(i.safety_stock)} · 在途 ${fmt(i.incoming)}</small></div>
      ${erpButton('buy','登记采购',i.sku,'btn small amberbtn')}</div>`).join(''),
      stamp(suggestions.length+' 种物料','amber')):'';
  let body;
  if(erpTab==='orders'){
    const states={waiting:['待齐料','amber'], reserved:['已预留','blue'], shipped:['已发货','mint'], cancelled:['已取消','quiet']};
    body=section('销售订单','sales',orders.map(o=>`<div class="erp-row">
      <div class="erp-name"><b>${esc(o.number)}</b><small>${o.source==='import'?'系统导入':'手动登记'} · ${clock(o.created_at)}</small></div>
      <div class="erp-info">${stamp(...states[o.status])}<small>${o.lines.map(erpLine).join(' · ')}</small></div>
      <div class="erp-ops">${o.status==='waiting'||o.status==='reserved'?erpButton('cancel','取消',o.id):''}
      ${o.status==='reserved'?erpButton('ship','登记发货',o.id,'btn small primary'):''}</div></div>`).join('')||
      empty('暂时没有销售单。新建订单后，齐料的订单会自动预留库存。'),
      erpButton('order','新建订单','','btn small','plus'));
  }else if(erpTab==='purchases'){
    body=section('采购与入库','desk',purchases.map(p=>`<div class="erp-row">
      <div class="erp-name"><b>${esc(p.number)}</b><small>${esc(p.supplier)||'采购单'} · ${clock(p.created_at)}</small></div>
      <div class="erp-info"><b>${esc(p.sku)} · 入库 ${fmt(p.received)} / ${fmt(p.qty)}</b>
      <small>${p.cancelled?'余量已取消':erpRest(p)?'待收 '+fmt(erpRest(p))+' 件':'已全部收齐'}</small></div>
      <div class="erp-ops">${erpRest(p)?erpButton('void','取消余量',p.id)+erpButton('receive','到货入库',p.id,'btn small primary'):''}</div></div>`).join('')||
      empty('暂时没有采购单。可根据补货建议登记采购，实际到货后再入库。'),
      erpButton('buy','新增采购','','btn small','plus'));
  }else if(erpTab==='movements'){
    body=section('库存流水','history',movements.map(m=>`<div class="erp-row">
      <div class="erp-name"><b>${esc(m.sku)} · ${esc(m.reason)}</b><small>${clock(m.at)} ${esc(m.reference)}</small></div>
      <div class="erp-info"><b>现存 ${erpSigned(m.delta)} · 预留 ${erpSigned(m.reserved_delta)}</b>
      <small>结余 ${fmt(m.on_hand)} · 可用 ${fmt(m.on_hand-m.reserved)}</small></div></div>`).join(''),
      stamp('最近 200 条'));
  }else{
    body=section('物料库存','box',items.map(i=>`<div class="erp-row">
      ${erpName(i)}
      <div class="erp-info"><b>可用 ${fmt(i.available)} 件</b><small>现存 ${fmt(i.on_hand)} · 预留 ${fmt(i.reserved)} · 待齐 ${fmt(i.waiting)} · 在途 ${fmt(i.incoming)}</small></div>
      <div class="erp-ops">${erpButton('adjust','盘点',i.sku)}${erpButton('buy','采购',i.sku)}</div></div>`).join(''),tools);
  }
  return `<div class="erp">${summary}${nav}${notices}${body}
    <p class="erp-note">按提交顺序整单预留，同一物料优先满足较早的订单。采购和发货仅登记实物变动，不向供应商或物流发送指令。</p></div>`;
}

function erpForm(title,path,fields,submit,message,tab){
  openSheet(title,`<form data-erp-form="${esc(path)}" data-request="${uid()}" data-success="${esc(message)}" data-tab="${tab}">
    ${fields}<button type="submit" class="btn primary block">${esc(submit)}</button></form>`);
}
const erpSku = (chosen='')=>`<label class="field">物料<select required name="sku">
  <option value="">选择物料</option>${snapshot.erp.items.map(i=>
    `<option value="${esc(i.sku)}" ${i.sku===chosen?'selected':''}>${esc(i.sku)} · ${esc(i.name)} · 可用 ${fmt(i.available)}</option>`).join('')}</select></label>`;
const erpQty = (qty,max=1000000,label='数量')=>amount('qty',label,qty,max,'1',1);
const erpOrderLine = (qty=1,sku='')=>`<div class="erp-order-line">${erpSku(sku)}${erpQty(qty)}
  <button type="button" class="iconbtn" data-erp="remove" aria-label="移除此行">${icon('close',16)}</button></div>`;
const erpRef = (prefix,label)=>field('number',label,erpNumber(prefix),'required maxlength="64"');

function erpNewOrder(){
  const options=snapshot.goals.filter(g=>g.qty>0&&!g.order?.shipped&&!snapshot.erp.orders.some(o=>o.number==='QC-'+g.id));
  const source=options.length?`<label class="field">套用已有经营目标<select name="goal">
    <option value="">手工录入</option>${options.map(g=>`<option value="${esc(g.id)}">${esc(g.title)} · ${fmt(g.qty)} 件</option>`).join('')}</select></label>`:'';
  erpForm('新建销售单','orders',`${source}${erpRef('SO','订单号')}
    <div id="erp-lines">${erpOrderLine()}</div>${erpButton('add','增加物料行','','subbtn','plus')}
    <p class="hint">整单库存充足时自动预留，未齐料的订单会排队。套用目标仅带入来源单号和需求量，请核对实际物料。目标中的库存快照独立保留。</p>`,
    '登记并核对库存','销售单已核对','orders');
}

document.addEventListener('change',event=>{
  const select=event.target;
  if(!select.matches('[data-erp-form] [name=goal]'))return;
  const match=snapshot.goals.find(g=>g.id===select.value);
  const number=select.form.elements.number;
  number.readOnly=!!match;
  number.value=match?'QC-'+match.id:erpNumber('SO');
  const matched=snapshot.erp.items.filter(i=>i.name===match?.product);
  select.form.querySelector('#erp-lines').innerHTML=erpOrderLine(match?.qty||1,matched.length===1?matched[0].sku:'');
});

document.addEventListener('click',event=>{
  const el=event.target.closest('[data-erp]');
  if(!el||changing||!snapshot?.erp)return;
  const {erp:action,code}=el.dataset;
  if(action==='referrals'){openReferrals();return}
  if(action==='autoReferrals'){if(snapshot.referral_simulation===true)openAutoReferrals();return}
  const {items,purchases,orders}=snapshot.erp;
  const item=items.find(i=>i.sku===code);
  const po=purchases.find(p=>p.id===code);
  const sale=orders.find(o=>o.id===code);
  if(action==='tab'){erpTab=code;render();return}
  if(action==='item'||!items.length){
    erpForm('新增物料','items',`${field('sku','物料编码','','required maxlength="64" placeholder="例如 A1-SILVER"')}
      ${field('name','名称和规格','','required maxlength="80" placeholder="例如 A1 耳机 · 雾银"')}
      <div class="formgrid">${amount('on_hand','期初现存',0,1000000000,'1')}${amount('safety_stock','安全库存',0,1000000,'1')}</div>
      <p class="hint">每个规格使用独立编码。安全库存用于计算补货建议，仍可用于销售。请以盘点实数建账。</p>`,
      '建立库存台账','物料已建账','items');
  }else if(action==='order'){
    erpNewOrder();
  }else if(action==='add'){
    const lines=sheet.querySelector('#erp-lines');
    if(lines.childElementCount>=32)return warn('每单最多 32 行物料。');
    lines.insertAdjacentHTML('beforeend',erpOrderLine());
    lines.lastElementChild.querySelector('select').focus();
  }else if(action==='remove'){
    if(sheet.querySelector('#erp-lines').childElementCount===1)return warn('至少保留一行物料。');
    el.closest('.erp-order-line').remove();
  }else if(action==='adjust'&&item){
    erpForm('盘点调整','adjust',`${erpName(item)}<input type="hidden" name="sku" value="${esc(item.sku)}">
      <p>现存 ${fmt(item.on_hand)} 件，已预留 ${fmt(item.reserved)} 件。</p>
      <div class="formgrid"><label class="field">调整方向<select name="sign"><option value="1">盘盈增加</option><option value="-1">盘亏减少</option></select></label>${erpQty('')}</div>
      ${field('note','盘点原因','','required maxlength="80"')}<p class="hint">输入实际差额。盘亏不能占用已预留库存。</p>`,'确认调整','库存已调整','items');
  }else if(action==='buy'){
    erpForm('登记采购','purchases',`${erpRef('PO','采购单号')}${erpSku(item?.sku)}
      ${erpQty(Math.min(1000000,item?.suggested||1),1000000,'采购数量')}${field('supplier','供应商（可选）','','maxlength="80"')}
      <p class="hint">登记后计入在途，实际到货验收后才增加库存。请先核对采购单，避免重复登记。</p>`,
      '登记在途采购','采购已登记','purchases');
  }else if(action==='receive'&&po){
    erpForm('到货入库','purchases/'+po.id+'/receive',`<b>${esc(po.number)} · ${esc(po.sku)}</b>
      ${field('receipt','本次收货凭单号','','required maxlength="64" placeholder="同一批次使用同一凭单号"')}
      ${erpQty(erpRest(po),erpRest(po),'本次实收数量')}
      <p class="hint">按验收合格数量分批登记，系统会重新检查等待中的销售单。</p>`,'确认入库','已入库并重新核对待齐订单','purchases');
  }else if(action==='void'&&po){
    erpForm('取消未到货数量','purchases/'+po.id+'/cancel',`<b>${esc(po.number)} · ${esc(po.sku)}</b><p>取消余下 ${fmt(erpRest(po))} 件。已入库记录保留。</p>`,'确认取消余量','未到部分已取消','purchases');
  }else if((action==='ship'||action==='cancel')&&sale){
    const ship=action==='ship';
    erpForm(ship?'登记发货':'取消销售单','orders/'+sale.id+'/'+action,`<b>${esc(sale.number)}</b>
      <p>${sale.lines.map(erpLine).join(' · ')}</p><p class="hint">${ship?'请核实货物确已发出。确认后将整单扣库，无法再次发货。':'取消后会释放本单预留，并自动核对其他未齐订单。'}</p>`,
      ship?'确认已发货并扣库':'确认取消销售单',ship?'已登记发货':'已取消订单','orders');
  }
});

document.addEventListener('submit',event=>{
  const f=event.target;
  if(!f.matches('[data-erp-form]'))return;
  event.preventDefault();
  if(changing)return;
  const form=new FormData(f);
  const path=f.dataset.erpForm;
  const data={request_id:f.dataset.request};
  for(const name of ['sku','name','number','receipt','supplier','note']){
    if(form.has(name))data[name]=form.get(name).trim();
  }
  for(const name of ['qty','on_hand','safety_stock']){
    if(form.has(name))data[name]=Number(form.get(name));
  }
  if(path==='orders'){
    delete data.sku;
    delete data.qty;
    const skus=form.getAll('sku');
    const amounts=form.getAll('qty');
    if(new Set(skus).size!==skus.length)return warn('请把重复的物料合并为一行。');
    data.lines=skus.map((sku,i)=>({sku,qty:Number(amounts[i])}));
  }else if(path==='adjust'){
    data.delta=Number(form.get('sign'))*data.qty;
    delete data.qty;
  }
  erpTab=f.dataset.tab;
  act('erp/'+path,data,f.dataset.success);
});

// Stable business IDs and times let the owner replay the example safely.
function referralExample(){
  const day=n=>1700000000+n*86400;
  const order={type:'order',at:day(3),amount_cents:36000,rate_bps:3000,eligible:true};
  return {simulation:true,as_of:day(40),events:[
    {type:'inquiry',at:day(0),lead:'sim-L1',source:'sim-A',qualified:true,follow_up:day(1)},
    {type:'inquiry',at:day(0),lead:'sim-L2',source:'sim-B',qualified:true,follow_up:day(1)},
    {type:'answer',at:day(0)+3600,lead:'sim-L1',follow_up:day(4)},
    {type:'answer',at:day(2),lead:'sim-L2',follow_up:day(4)},
    {...order,order:'sim-O1',lead:'sim-L1',source:'sim-A'},
    {...order,order:'sim-O2',lead:'sim-L2',source:'sim-B'},
    {...order,order:'sim-O3'},
    {type:'refund',at:day(23),order:'sim-O2',proof:'sim-refund',refund_cents:36000},
    {type:'ticket',at:day(23)+3600,ticket:'sim-T1',order:'sim-O2',follow_up:day(24)},
    {type:'accept',at:day(23)+7200,ticket:'sim-T1',follow_up:day(26)},
    {type:'follow_up',at:day(25),ticket:'sim-T1',proof:'sim-visit'},
    {type:'review',at:day(34),order:'sim-O1',statement:'sim-statement',approved_cents:10800},
    {type:'payment',at:day(36),order:'sim-O1',receipt:'sim-receipt',paid_cents:10800,cost_cents:800,tax_cents:0}
  ]};
}

const referralDate=t=>new Date(t*1000).toLocaleString('zh-CN',{hour12:false});
const referralRow=(name,status,body)=>`<article><div class="toolbar"><b>${esc(name)}</b>${status}</div>${body}</article>`;
function referralAmounts(values){
  const wide=values.some(([,n])=>money(n).length>10);
  return `<div class="ref-funds${wide?' ref-wide':''}">${values.map(([label,n])=>`<div>${label}<b${n<0?' class="loss"':''}>${money(n)}</b></div>`).join('')}</div>`;
}
function referralReminders(reminders){
  const pending=reminders.filter(r=>!r.resolved);
  return `<h3>内部提醒 · 待跟进 ${pending.length} · 已处理 ${reminders.length-pending.length}</h3>
    ${pending.map(r=>`<p class="erp-warn">${esc(r.id)} · 应于 ${referralDate(r.due_at)} 跟进</p>`).join('')}`;
}
function referralContacts(leads,tickets,reviews=[],visitReviews=[]){
  const pending=new Set();
  for(const r of reviews)for(const o of r.orders)if(o.lead)pending.add(r.source+'/'+o.lead);
  const disputed=new Map();
  for(const v of visitReviews){
    if(!disputed.has(v.ticket))disputed.set(v.ticket,[]);
    disputed.get(v.ticket).push(`<p class="ref-code">${esc(v.proof)} · ${referralDate(v.at)}</p>`);
  }
  const decision=l=>{
    if(!l.decision_at&&pending.has(l.source+'/'+l.lead))return '<p class="erp-warn">已收到支付凭证 · 发布回执待核，请勿催单</p>';
    if(!l.answered_at)return '';
    if(!l.decision_at)return `<p class="erp-warn">等待客户回应 · 执行端负责 · 复查 ${referralDate(l.decision_due_at)}</p>`;
    return l.declined_proof?`<p>已确认未成交 · ${referralDate(l.decision_at)} · 凭证 ${esc(l.declined_proof)}</p>`:
      `<p>已关联厂商订单 · ${referralDate(l.decision_at)}</p>`;
  };
  return `<h3>匿名咨询 · ${leads.filter(l=>l.qualified).length} / ${leads.length} 有效</h3>
    ${leads.map(l=>referralRow(l.lead+' · '+l.source,stamp(l.qualified?'有效':'未达条件',l.qualified?'blue':'quiet'),`
      <p>咨询 ${referralDate(l.at)} · 首次复查 ${referralDate(l.follow_up)}</p>
      <p>${l.answered_at?(l.answered_at>=l.follow_up?'逾期答复 ':'已答复 ')+referralDate(l.answered_at):'待答复 · 执行端负责'}</p>${decision(l)}`)).join('')}
    <h3>售后工单 · ${tickets.length} 单</h3>
    ${tickets.map(t=>referralRow(t.ticket+' · '+t.order,t.closed_at?stamp('已回访','mint'):t.accepted_at?stamp('厂商已接手','blue'):stamp('执行端负责','amber'),`
      <p>${t.accepted_at?'厂商确认 '+referralDate(t.accepted_at):'等待厂商确认接手'} · 复查 ${referralDate(t.follow_up)}</p>
      ${disputed.has(t.ticket)?`<p class="erp-warn">回访凭证冲突，请内部复核</p>${disputed.get(t.ticket).join('')}`:''}
      ${t.closed_at?`<p>回访凭证 ${esc(t.proof)} · ${referralDate(t.closed_at)}</p>`:''}`)).join('')}`;
}

function referralSummary({as_of,leads,orders,tickets,reminders,totals}){
  if(!as_of)return empty('暂无演练记录。合并样例可查看到账、退款和来源待核三种情况。');
  const states={unverified:['来源待核','amber'],excluded:['不计佣','quiet'],estimated:['待审核','blue'],
    approved:['已核销','blue'],paid:['已到账','mint'],refunded:['已全额退款','quiet']};
  const funds=o=>referralAmounts([['预计',o.estimated_cents],['已审核',o.approved_cents],
    ['已到账',o.paid_cents],['净佣金',o.net_cents]]);
  return `<p>模拟时间 ${referralDate(as_of)} · 各阶段金额不可相加</p>${funds(totals)}
    ${referralReminders(reminders)}
    <h3>厂商订单 · ${orders.length} 笔</h3>
    ${orders.map(o=>referralRow(o.order,stamp(...states[o.status]),`
      <p>来源 ${esc(o.source||'待核')} · 咨询 ${esc(o.lead||'未关联')} · ${referralDate(o.at)}</p>
      <p>订单 ${money(o.amount_cents)} · 比例 ${fmt(o.rate_bps/100)}%</p>${funds(o)}
      ${o.statement?`<p>核销单 ${esc(o.statement)} · ${referralDate(o.reviewed_at)}</p>`:''}
      ${o.receipt?`<p>到账凭证 ${esc(o.receipt)} · ${referralDate(o.paid_at)}</p>
        <p>成本 ${money(o.cost_cents)} · 税费 ${money(o.tax_cents)}</p>`:''}
      ${o.refunded_at?`<p>退款凭证 ${esc(o.proof)} · ${referralDate(o.refunded_at)}</p>`:''}`)).join('')}
    ${referralContacts(leads,tickets)}`;
}

// Keep free text out of the upload. The host still enforces the full event
// schema, chronology, proof uniqueness and settlement rules.
function anonymousStatement(data){
  if(data?.simulation!==true||!Number.isSafeInteger(data.as_of)||!Array.isArray(data.events)||
     Object.keys(data).length!==3||data.events.length>100)return false;
  const types=new Set(['inquiry','answer','decline','order','review','payment','refund','ticket','accept','follow_up']);
  const ids=new Set(['lead','source','order','statement','receipt','proof','ticket']);
  const numbers=new Set(['at','follow_up','amount_cents','rate_bps','approved_cents','paid_cents','cost_cents','tax_cents','refund_cents']);
  return data.events.every(e=>types.has(e?.type)&&Object.entries(e).every(([key,value])=>{
    if(key==='type')return true;
    if(key==='qualified'||key==='eligible')return typeof value==='boolean';
    if(numbers.has(key))return Number.isSafeInteger(value);
    if(e.type==='order'&&(key==='lead'||key==='source')&&value===null)return true;
    return ids.has(key)&&typeof value==='string'&&/^sim-[a-zA-Z0-9_-]{1,36}$/.test(value);
  }));
}

// This isolated dialog never hydrates the regular inventory or sales snapshot.
function openReferrals(){
  openSheet('转介对账演练',`<div id="referrals" class="ref-report">
    <p>仅合并匿名模拟记录，不影响库存和真实收入。重复合并相同记录不会重复计佣。</p>
    <div class="toolbar">
      <button type="button" class="btn primary" data-example>合并模拟样例</button>
      <button type="button" class="subbtn" data-download>下载样例 JSON ${icon('download',16)}</button>
    </div>
    <details><summary>导入模拟对账单</summary>
      <p>请按样例填写。仅限 sim- 开头的匿名编号，最多 100 条、64 KiB。禁止填写真实订单、私信或个人信息。</p>
      <label class="field">JSON 文件<input type="file" accept=".json,application/json"></label>
      <button type="button" class="btn block" data-merge>合并文件</button>
    </details>
    <div role="status" class="sub"></div>
    <div data-report></div>
  </div>`,true);
  const view=sheet.querySelector('#referrals'), status=view.querySelector('[role=status]');
  const active=()=>sheet.open&&view.isConnected&&!authNeeded;
  sheet.addEventListener('close',()=>view.replaceChildren(),{once:true});
  async function load(mode){
    if(!active())return;
    const controls=view.querySelectorAll('button,input');
    controls.forEach(el=>el.disabled=true);
    sheet.querySelector('.error').textContent='';
    status.textContent=mode?'正在合并模拟记录…':'正在读取演练记录…';
    try{
      let body;
      if(mode==='file'){
        const file=view.querySelector('input').files[0];
        if(!file||file.size>65536)throw Error('请选择不超过 64 KiB 的模拟 JSON 文件。');
        body=JSON.parse(await file.text());
        if(!anonymousStatement(body))throw Error('仅支持模拟对账单，请核对匿名编号、字段和条数。');
      }else if(mode==='example')body=referralExample();
      if(!active())return;
      const result=await request(body?'referrals/import':'referrals',body);
      if(!active())return;
      view.querySelector('[data-report]').innerHTML=referralSummary(result);
      status.textContent=body?'模拟对账单已合并。':'';
      if(body){
        view.querySelector('details').open=false;
        view.querySelector('input').value='';
      }
    }catch(err){
      status.textContent='';
      if(active())warn(err instanceof SyntaxError?'JSON 格式有误，请核对样例。':err.message);
    }finally{
      controls.forEach(el=>el.disabled=false);
    }
  }
  view.querySelector('[data-example]').onclick=()=>load('example');
  view.querySelector('[data-merge]').onclick=()=>load('file');
  view.querySelector('[data-download]').onclick=()=>{
    const blob=new Blob([JSON.stringify(referralExample(),null,2)],{type:'application/json'});
    const a=document.createElement('a');
    a.href=URL.createObjectURL(blob);
    a.download='QCOPC-referrals-example.json';
    a.click();
    setTimeout(()=>URL.revokeObjectURL(a.href),30000);
  };
  load();
}

// The bank receipt belongs to the whole batch. Orders only link to the split.
function withdrawalRow(w){
  const credited=w.status==='credited';
  const status=credited?stamp('已到账','mint'):w.status==='awaiting_bank'?stamp('待银行回单','blue'):stamp('待核实','amber');
  const amounts=w.withdrawn_at?`提现金额 ${money(w.gross_cents)} · 手续费 ${money(w.fee_cents)} · `:'';
  const allocation=a=>`<li>
    <p class="ref-code">订单 ${esc(a.order)} · 联盟转化 ${esc(a.action)} · 报表 OID ${esc(a.statement_oid)} <span>来源 ${esc(a.source)}</span></p>
    <p>拨款 ${money(a.gross_cents)} · 分摊手续费 ${money(a.fee_cents)} · 到账 <b>${money(a.received_cents)}</b></p>
  </li>`;
  return referralRow(w.batch,status,`
    <p class="ref-code">提现参考号 ${esc(w.reference||'待核')}${w.withdrawn_at?' · '+referralDate(w.withdrawn_at):''}</p>
    ${w.transaction?`<p class="ref-code">银行流水 ${esc(w.transaction)}${w.booked_at?' · '+referralDate(w.booked_at):''}</p>`:''}
    ${w.bank_reference&&w.bank_reference!==w.reference?`<p class="ref-code">银行参考号 ${esc(w.bank_reference)}</p>`:''}
    ${!credited&&w.bank_status==='booked'?`<p>待核回单金额 ${money(w.bank_credit_cents)}，尚未分摊</p>`:''}
    <p>${amounts}银行实收 <b>${money(credited?w.credit_cents:0)}</b></p>
    ${w.reason?`<p class="erp-warn ref-code">${esc(w.reason)}</p>`:''}
    ${credited?`<details data-withdrawal="${esc(w.batch)}"><summary>查看分摊 · ${w.allocations.length} 笔订单</summary>
      <ol>${w.allocations.map(allocation).join('')}</ol></details>`:'<p>暂不计入来源收益</p>'}`);
}

function receiptReviews(reviews){
  if(!reviews.length)return '';
  const evidence=o=>`<div class="toolbar">
    <div class="ref-code">订单 ${esc(o.order)}<br>支付凭证 ${esc(o.payment)}</div>
    <button class="subbtn" type="button" data-review-order="${esc(o.order)}" aria-label="定位凭证 · ${esc(o.order)}">定位凭证</button>
  </div>`;
  return `<h3>发布回执待核 · ${reviews.length} 个来源</h3>
    <p>以下订单暂不计成交和收益，无需联系客户。</p>
    ${reviews.map(r=>`<section class="ref-review">
      <div class="toolbar"><b>${esc(r.label)}</b>${stamp(r.owner+'负责','amber')}</div>
      <p>${['waiting','throttled'].includes(r.status)?'主机自动':'内部'}复查 ${referralDate(r.review_at)} · 已查询 ${fmt(r.attempts)} / ${fmt(r.limit)} 次</p>
      <p>${esc(r.next_step)}</p>
      <p class="ref-code">编号 ${esc(r.id)}<br>来源 ${esc(r.source)} · 任务 ${esc(r.job_id)}</p>
      ${r.orders.map(evidence).join('')}
    </section>`).join('')}`;
}

function settlementReviews(orders){
  const held=orders.filter(o=>o.settlement_review?.payment_confirmed);
  if(!held.length)return '';
  return `<h3>内部核账 · ${held.length} 笔</h3>
    <section class="ref-review">
      <p>已确认支付，无需催单。执行端立即核对结算凭证，争议款暂不计入来源。</p>
      ${held.map(o=>`<div class="toolbar">
        <div class="ref-code">订单 ${esc(o.order)}<br>来源 ${esc(o.source)}</div>
        <button class="subbtn" type="button" data-review-order="${esc(o.order)}" aria-label="定位结算凭证 · ${esc(o.order)}">定位凭证</button>
      </div>`).join('')}
    </section>`;
}

// A missing fee is unknown. Only an explicit zero can be shown as free.
function sourceResult(cash,net){
  const result=net==null?'待核':money(net);
  return `<div class="toolbar ref-result"><span>现金净入 ${money(cash)}</span>
    <b${net==null||net<0?' class="erp-warn"':''}>扣费后收益 ${result}</b></div>`;
}
function sourceCosts({source,source_cost:c}){
  if(!c)return '';
  const verified=c.status==='verified';
  const estimate=c.estimate_cents==null?'':`预估 ${money(c.estimate_cents)} · `;
  const incurred=c.incurred_cents==null?'待核':money(c.incurred_cents);
  const allocations=c.allocations.map(a=>`<p class="ref-code">订单 ${esc(a.order)} · ${verified?'已分摊':'待核分摊'} ${money(a.allocated_cents)}
    <br>分摊凭证 ${esc(a.proof)}${!verified&&a.cost_proof?` · 关联制作费 ${esc(a.cost_proof)}`:''}</p>`).join('');
  return `<div class="ref-cost">
    <p>制作费 · ${estimate}已发生 ${incurred}</p>
    ${verified?`<p>按单已分摊 ${money(c.allocated_cents)} · 按篇另扣 ${money(c.extra_cents)}</p>`:
      `<p class="erp-warn">${esc(c.reason)}</p>`}
    ${c.missing_orders?.length?`<p class="ref-code">缺归属凭证的订单 · ${c.missing_orders.map(esc).join('、')}</p>`:''}
    ${c.conflict_proofs?.length?`<p class="ref-code">待核费用凭证 · ${c.conflict_proofs.map(esc).join('、')}</p>`:''}
    ${sourceResult(c.cash_cents,verified?c.net_cents:null)}
    ${c.proof||c.estimate_proof||allocations?`<details data-cost-source="${esc(source)}"><summary>查看费用凭证</summary>
      ${c.estimate_proof?`<p class="ref-code">预估凭证 ${esc(c.estimate_proof)}</p>`:''}
      ${c.proof?`<p class="ref-code">制作费凭证 ${esc(c.proof)}</p>`:''}${allocations}</details>`:''}
  </div>`;
}

// Automatic evidence is read-only and never merged with imported examples.
function automaticReport({as_of,sources,source_totals:totals,orders,leads,tickets,reminders,statement_sync,withdrawals=[],receipt_reviews=[],visit_reviews=[]}){
  const pending=statement_sync?.pending;
  const progress=pending?`<p class="ref-code" role="status">模拟账单 ${esc(pending.id)} · 第 ${fmt(pending.next_page)}/${fmt(pending.pages)} 页${pending.retry_at?'待自动重试':'读取中'}，已暂存 ${fmt(pending.staged)} 行。整批通过后更新归因。</p>`:
    statement_sync?.completed?`<p class="ref-code">最近核对的模拟账单 · ${esc(statement_sync.completed)}</p>`:'';
  if(!as_of&&!sources.length&&!withdrawals.length)return progress||empty('等待本地模拟厂商推送订单和归因凭证。');
  const states={
    unverified:['待核实','amber'],placed:['已下单','quiet'],excluded:['不计佣','quiet'],
    estimated:['已支付 · 待审核','blue'],approved:['已审核','blue'],disbursed:['已拨款 · 待到账','blue'],
    received:['已到账','mint'],refunded:['已退款','quiet'],clawback_due:['待扣回','amber'],reversed:['已扣回','quiet']
  };
  const adjustments=o=>`<p>订单退款 ${money(o.refunded_cents)} · 佣金扣回 ${money(o.reversed_cents)} · 成本 ${money(o.cost_cents)} · 税费 ${money(o.tax_cents)}</p>
    ${o.fee_cents?`<p>到账金额已扣提现手续费 ${money(o.fee_cents)}</p>`:''}
    ${o.outstanding_cents?`<p class="erp-warn">待扣回 ${money(o.outstanding_cents)}，待厂商确认</p>`:''}`;
  const titles=new Map(snapshot.jobs.filter(j=>j.status==='published'&&j.receipt)
    .map(j=>[j.receipt,[j.platform,j.draft?.title].filter(Boolean).join(' · ')]));
  const sourceRow=s=>referralRow(titles.get(s.source)||'匿名来源',stamp(fmt(s.orders)+' 笔成交','blue'),`
    <p class="ref-code">${esc(s.source)}</p>
    <p>有效咨询 ${fmt(s.qualified_leads)} · 直接成交 ${fmt(s.direct)} · 咨询后成交 ${fmt(s.assisted??s.orders-s.direct)}${s.path_pending?' · 路径待核 '+fmt(s.path_pending):''}</p>
    ${referralAmounts([['预计',s.estimated_cents],['已到账',s.received_cents],['待扣回',s.outstanding_cents],['按单净佣金',s.net_cents]])}
    ${adjustments(s)}
    ${sourceCosts(s)}`);
  const evidenceRows=o=>{
    const rows=[['归因',o.proof,o.attributed_at],['支付',o.payment,o.paid_at]];
    const review=o.settlement_review;
    if(review){
      for(const [label,items] of [['审核',review.reviews],['拨款',review.payouts],['到账',review.receipts]]){
        for(const item of items)rows.push([label,item.id,item.at,item.cents]);
      }
    }else{
      rows.push(['审核',o.statement,o.reviewed_at],['拨款',o.payout,o.disbursed_at],['到账',o.receipt,o.received_at]);
    }
    if(o.action_id&&o.action_id!==o.proof)rows.push(['联盟转化',o.action_id,o.attributed_at]);
    for(const item of o.refunds)rows.push(['退款',item.id,item.at,item.cents]);
    for(const item of o.reversals)rows.push(['扣回',item.id,item.at,item.cents]);
    return rows.filter(([,id])=>id).sort((a,b)=>a[2]-b[2]).map(([key,id,at,cents])=>
      `<p>${key}凭证 ${esc(id)}${cents!=null?' · '+money(cents):''} · ${referralDate(at)}</p>`).join('');
  };
  const orderRow=o=>{
    const path=o.path==='direct'?'直接下单':o.path==='assisted'?'咨询 '+esc(o.lead):
      '路径待核'+(o.lead?' · 咨询 '+esc(o.lead):'');
    const evidence=evidenceRows(o);
    const receipts=o.settlement_review?.receipts;
    const inconsistent=receipts?.some(r=>r.cents!==receipts[0].cents);
    return referralRow(o.order,stamp(...(states[o.status]||states.unverified)),`
      <p>${path} · 来源 <span class="ref-code">${esc(o.source||'待核')}</span></p>
      ${o.withdrawal?`<p class="ref-code">提现批次 ${esc(o.withdrawal)}</p>`:''}
      ${o.reason?`<p class="erp-warn">${esc(o.reason)}</p>`:''}
      ${inconsistent?'<p class="erp-warn">回单金额不一致，请逐张核对，暂不计入来源</p>':''}
      ${o.unallocated_cents?`<p class="erp-warn">争议入账 ${money(o.unallocated_cents)}，暂不计入来源或净佣金</p>`:''}
      <p>厂商订单 ${money(o.amount_cents)} · 预计佣金 ${money(o.estimated_cents)}</p>
      ${referralAmounts([['已审核',o.approved_cents],['已拨款',o.disbursed_cents],['已到账',o.received_cents],['净佣金',o.net_cents]])}
      ${adjustments(o)}
      ${evidence?`<details data-order="${esc(o.order)}"><summary>查看凭证</summary>
        ${o.placed_at?`<p>下单时间 ${referralDate(o.placed_at)}</p>`:''}${evidence}</details>`:''}`);
  };
  return `${progress}<p>${as_of?'模拟时间 '+referralDate(as_of)+' · ':''}各阶段金额不可相加</p>
    ${receiptReviews(receipt_reviews)}
    ${settlementReviews(orders)}
    ${referralReminders(reminders)}
    ${withdrawals.length?`<h3>提现对账 · ${withdrawals.length} 个批次</h3>${withdrawals.map(withdrawalRow).join('')}`:''}
    <h3>来源收益 · ${sources.length} 个来源</h3>
    ${totals&&(sources.length||totals.pending)?`<div class="ref-total">
      <b>来源合计</b>
      ${sourceResult(totals.cash_cents,totals.pending?null:totals.net_cents)}
      ${totals.pending?`<p class="erp-warn">${fmt(totals.pending)} 个来源费用待核</p>`:''}
      ${totals.unmatched?.length?`<p class="ref-code">待核原文 · ${totals.unmatched.map(esc).join('、')}</p>`:''}
      <p>现金净入为到账减去实际扣回。按单净佣金已扣成本与税费，制作费仅扣未分摊部分。</p>
    </div>`:''}
    ${sources.map(sourceRow).join('')}
    <h3>厂商订单 · ${orders.length} 笔</h3>
    ${orders.map(orderRow).join('')}
    ${referralContacts(leads,tickets,receipt_reviews,visit_reviews)}`;
}

function openAutoReferrals(){
  openSheet('自动转介对账 · 模拟',`<div id="auto-referrals" class="ref-report">
    <div class="toolbar"><span class="sub">每 5 秒刷新，不计入真实收入</span>
      <button class="subbtn" type="button">立即刷新</button></div>
    <div role="status" class="sub">正在核对模拟数据…</div><div data-report></div>
  </div>`,true);
  const view=sheet.querySelector('#auto-referrals'), report=view.querySelector('[data-report]');
  const update=view.querySelector('button'), status=view.querySelector('[role=status]');
  const session=token;
  const active=()=>sheet.open&&view.isConnected&&!authNeeded&&token===session&&snapshot?.referral_simulation===true;
  report.onclick=event=>{
    const button=event.target.closest('button[data-review-order]');
    if(!button||!active())return;
    const details=[...report.querySelectorAll('details[data-order]')].find(d=>d.dataset.order===button.dataset.reviewOrder);
    if(!details)return;
    details.open=true;
    details.querySelector('summary').focus({preventScroll:true});
    details.scrollIntoView({block:'center'});
  };
  let timer, version='';
  sheet.addEventListener('close',()=>{clearTimeout(timer);view.replaceChildren()},{once:true});
  async function load(){
    clearTimeout(timer);
    if(!active()){view.replaceChildren();return}
    update.disabled=true;
    try{
      const data=await request('referrals/auto');
      if(!active())return;
      if(data.simulation!==true)throw Error();
      const next=JSON.stringify(data);
      if(version!==next){
        const key=d=>d.dataset.order||(d.dataset.costSource?'cost:'+d.dataset.costSource:'batch:'+d.dataset.withdrawal);
        const open=new Set([...report.querySelectorAll('details[open]')].map(key));
        report.innerHTML=automaticReport(data);
        for(const d of report.querySelectorAll('details'))d.open=open.has(key(d));
        version=next;
      }
      status.textContent='';
    }catch{
      if(active()){
        report.replaceChildren();
        version='';
        status.textContent='暂时无法核对模拟数据，正在重试。';
      }
    }finally{
      if(active()){
        update.disabled=false;
        timer=setTimeout(load,5000);
      }else view.replaceChildren();
    }
  }
  update.onclick=load;
  load();
}
