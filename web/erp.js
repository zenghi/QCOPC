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
    ${kpi('purchases','在途采购',shipping,'单')}</div>`;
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
