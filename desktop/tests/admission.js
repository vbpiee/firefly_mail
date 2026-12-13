async function runAcceptance(fixture) {
  const observed = [];
  const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
  const q = selector => document.querySelector(selector);
  const button = name => [...document.querySelectorAll('button')].find(b => (b.getAttribute('data-label') || b.textContent?.trim()) === name);
  let step = '打开桌面窗口';
  async function until(read, description) {
    const end = Date.now() + 20000;
    do {
      const value = await read();
      if (value) return value;
      await sleep(50);
    } while (Date.now() < end);
    throw Error(step + ' / ' + description + ' / ' + document.body.innerText);
  }
  async function click(name) { (await until(() => button(name), name)).click(); await sleep(70); }
  async function fill(selector, value) {
    const el = await until(() => q(selector), selector);
    const prototype = Object.getPrototypeOf(el);
    Object.getOwnPropertyDescriptor(prototype, 'value').set.call(el, String(value));
    el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input', {bubbles:true}));
    await sleep(50);
  }
  async function login(name) {
    await fill('.login input[list]',name);
    await fill('input[type=password]','fixture-only');
    await click('登录');
    await until(() => button('锁定账号'),name);
  }
  async function policy(fields, expected = '准入设置已保存') {
    await click('节点管理');
    for (const [name,value] of Object.entries(fields)) await fill('[name='+name+']',value);
    await click('保存准入设置');
    const result = await until(() => q('output')?.innerText.includes(expected) && q('output').innerText,expected);
    return result;
  }
  async function pick(name){
    await invoke('fixture_picker',{name});
    await click('选择 U 盘…');
    await until(()=>!q('article fieldset')?.disabled,'选盘完成');
  }
  async function receive(media, expected) {
    await click('U盘管理与同步');
    await pick(media);
    await click('接收邮件');
    const report = await until(() => {
      const value = q('article pre')?.textContent || '';
      return expected.every(e => value.includes(e)) && value;
    }, expected.join('/'));
    observed.push(step+' · '+report);
  }
  async function denied(cmd,args,reason) {
    try { await invoke(cmd,args); }
    catch(e) { if(String(e).includes(reason)) return; throw e; }
    throw Error(cmd+' 意外成功');
  }
  try {
    step='注册密码确认';
    await click('创建账号');
    await fill('.login input[list]','验收账号');
    await fill('input[type=password]','fixture-only');
    await fill('label:last-of-type input','wrong-password');
    await click('确认创建');
    await until(()=>q('.error')?.textContent.includes('不一致'),'密码不一致');
    if((await invoke('accounts')).includes('验收账号'))throw Error('错误密码创建了账号');
    await fill('label:last-of-type input','fixture-only');
    await click('确认创建');
    await click('新建身份');
    await fill('[role=dialog] input','家庭私密号');
    await click('保存身份');
    await until(()=>q('article .identity img')&&q('.identity h2')?.textContent==='家庭私密号','显示新名片与二维码');
    const [identity]=await invoke('identities');
    if((await invoke('decode_card',{card:q('.identity textarea').value})).pk_fp!==identity.pk_fp)throw Error('名片无法导入');
    await click('U盘管理与同步');
    await pick('blank');
    await click('初始化 U 盘');
    await until(()=>q('article h3')?.innerText.includes('归属盘'),'初始化归属盘');
    const check=q('article input[type=checkbox]');
    if(!check||check.checked)throw Error('初始化绑定非空');
    check.click();await click('保存绑定');
    await until(()=>q('article pre')?.innerText.includes('已保存'),'绑定写入');
    await click('锁定账号');
    await login('admin');
    await click('U盘管理与同步');
    await pick('blank');
    await until(()=>q('article h3')?.innerText.includes('访客盘'),'访客权限');
    if(button('保存绑定'))throw Error('访客可见绑定按钮');
    observed.push('注册密码校验、身份名片与二维码、初始化空名单、保存绑定、跨账号访客隔离通过');
    step='管理员设置';
    await click('节点管理');
    const defaults = {direct_limit:20,public_limit:5,cold_limit:5,pow_bits:20};
    for(const [key,v] of Object.entries(defaults)) {
      await until(() => q('[name='+key+']')?.value === String(v),key);
    }
    observed.push('默认值 · DIRECT 20 / PUBLIC 5 / 冷启动 5 / PoW 20');
    step='节点角色';
    await fill('article select','CORE_NODE');
    await until(asyncRole,'核心节点');
    function asyncRole(){ return q('article select').value === 'CORE_NODE'; }
    if(await invoke('get_role')!=='CORE_NODE') throw Error('角色保存失败');
    await fill('article select','FIREFLY_NODE');
    if(await invoke('get_role')!=='FIREFLY_NODE') throw Error('角色恢复失败');
    observed.push('节点角色 · 核心节点与萤火节点双向切换成功');
    step='骨干盘登记';
    await click('U盘管理与同步');
    await pick('backbone');
    await click('接收邮件');
    await until(()=>q('article .error')?.textContent.includes('尚未授权'),'未授权骨干盘');
    await click('授权骨干盘');
    await until(()=>q('article pre')?.textContent.includes('已授权骨干盘'),'骨干盘登记');
    await click('双向同步');
    await until(()=>q('article pre')?.textContent.includes('第 2 代'),'已授权骨干盘写回');
    observed.push('骨干盘 · 登记前接收被拒；登记后双向同步发布第 2 代');
    step='非法黑名单指纹';
    await policy({banned:'1234'},'核对');
    observed.push('短指纹保存被拒绝');
    await policy({direct_limit:1,public_limit:1,banned:fixture.banned});
    step='混合定向批次';
    await receive('mixed',['新入池 2，已在池 0，拒收 2','定向配额 1','黑名单 1','本账号新收 2']);
    const last = await until(() => [...document.querySelectorAll('.list button')].find(b=>b.textContent.includes(fixture.last)),fixture.last);
    if(document.querySelectorAll('.list button').length!==2) throw Error('收件箱数量错误');
    await click('收件箱'); last.click();
    await until(()=>q('article .body')?.textContent.includes('投递核对'), '打开批末正文');
    observed.push('批末合法邮件 · '+fixture.last+' · '+q('article .body').textContent);
    await click('传递报告');
    await until(()=>q('article').innerText.includes('黑名单 1'),'传递报告');
    step='解封并重读同代';
    await policy({direct_limit:2,banned:''});
    await receive('mixed',['新入池 2，已在池 2，拒收 0','本账号新收 2']);
    if(document.querySelectorAll('.list button').length!==4) throw Error('重试后收件箱数量错误');
    await click('双向同步');
    await until(()=>q('article pre')?.innerText.includes('第 2 代'),'双向写回');
    observed.push('双向写回 · '+q('article pre').innerText);
    step='PoW 门槛';
    await policy({pow_bits:32});
    await receive('public',['新入池 0，已在池 0，拒收 3','PoW 门槛 3']);
    step='空间配额';
    await policy({pow_bits:20,pool_bytes:1});
    await receive('public',['新入池 0，已在池 0，拒收 3','空间配额 3']);
    step='冷启动';
    await policy({public_limit:5,pool_bytes:1048576,cold_limit:1});
    await receive('public',['新入池 2，已在池 0，拒收 1','冷启动限流 1']);
    step='同代重试冷启动';
    await receive('public',['新入池 0，已在池 2，拒收 1','冷启动限流 1']);
    step='公共配额';
    await policy({public_limit:1,cold_limit:5});
    await receive('public',['新入池 0，已在池 2，拒收 1','公共配额 1']);
    step='放宽公共配额';
    await policy({public_limit:2});
    await receive('public',['新入池 1，已在池 2，拒收 0']);
    await click('节点管理');
    await policy({banned:fixture.banned});
    const saved=await invoke('get_policy');
    step='锁屏权限';
    await click('锁定账号');
    await denied('save_policy',{policy:{...saved,direct_limit:99}},'已锁定');
    observed.push('锁屏 · 后端拒绝修改设置');
    step='普通账号权限';
    await login('reader');
    if(button('节点管理') || q('.policy') || document.querySelectorAll('.list button').length) throw Error('普通账号页面隔离失败');
    await denied('save_policy',{policy:{...saved,direct_limit:99,banned:[]}},'管理员');
    await denied('get_policy',{},'管理员');
    await denied('set_role',{role:'CORE_NODE'},'authentication');
    await click('U盘管理与同步');
    if(button('授权骨干盘')) throw Error('普通账号可见管理入口');
    await denied('authorize_core',{path:fixture.media+'/backbone'},'authentication');
    await denied('usb_receive',{path:fixture.media+'/backbone'},'管理员');
    await click('传递报告');
    await until(()=>q('article').innerText.includes('暂无记录'),'普通账号报告');
    observed.push('普通账号 · 无节点管理及骨干盘授权按钮；后端拒绝读取/更改准入设置及更改角色；本人报告为空');
    await click('锁定账号');
    await login('admin');
    await click('节点管理');
    await until(()=>q('[name=banned]')?.value===fixture.banned,'封禁设置持久化');
    if (JSON.stringify(saved)!==JSON.stringify(await invoke('get_policy')) || await invoke('get_role')!=='FIREFLY_NODE') throw Error('普通账号改动了设置');
    await click('传递报告');
    await until(()=>q('article').innerText.includes('空间配额 3'),'报告持久化');
    observed.push('管理员重新登录 · 指纹及全部配额保持一致，传递报告可回看');
    step='私信与公共邮件';
    await click('新建邮件');
    if(!button('发送').disabled || !q('#address-search'))throw Error('空收件人仍可发送');
    const [myId]=await invoke('identities');
    await denied('send_message',{sender:myId.pk_fp,recipient:'',subject:'',text:'test',kind:'DIRECT'},'私信须选择收件人');
    await click('新建公共邮件');
    if(!q('.public-address')?.textContent.includes('Public')||q('#address-search'))throw Error('公共收件人未固定');
    await click('Public 广场');
    const publicRow=await until(()=>q('.list button'),'公共邮件');
    publicRow.click();
    await until(()=>q('.mail-meta')?.textContent.includes('Public'),'公共邮件详情');
    if(q('.mail-meta').textContent.includes('未记录'))throw Error('新收到的公共邮件缺少时间戳');
    await click('添加发件人为联系人（未核验）');
    await until(()=>button('已在联系人中'),'联系人导入');
    await click('新建邮件');
    q('#address-search').focus();
    const option=await until(()=>q('.address-menu button'),'候选联系人');
    if(!option.textContent.includes('未核验'))throw Error('缺少核验状态');
    option.dispatchEvent(new MouseEvent('mousedown',{bubbles:true}));
    await until(()=>!button('发送').disabled,'已选择收件人');
    await fill('#compose-subject','草稿测试主题');
    await fill('.message-editor','草稿内容验证');
    await click('保存草稿');
    await until(()=>q('article').innerText.includes('草稿测试主题'),'草稿已保存');
    await click('删除草稿');
    await until(()=>!q('article').innerText.includes('草稿测试主题'),'草稿已删除');
    await click('新建公共邮件');
    await fill('#compose-subject','自发公共贴');
    await fill('.message-editor','自发公共广场时间戳核对');
    await click('发送至 Public');
    const selfPub=await until(()=>[...document.querySelectorAll('.list button')].find(b=>b.textContent.includes('自发公共贴')),'自发公共贴');
    selfPub.click();
    await until(()=>q('.mail-meta')?.textContent.includes('自发公共贴')||q('article h2')?.textContent.includes('自发公共贴'),'打开自发公共贴');
    if(q('.mail-meta').textContent.includes('未记录'))throw Error('自发公共邮件缺少本机接收时间');
    if(button('添加发件人为联系人（未核验）'))throw Error('自发公共邮件不应显示添加自己为联系人');
    observed.push('空私信被前后端拒绝，公共邮件固定 Public，自发公共邮件含接收时间，草稿保存删除与导入联系人选择收件人通过');

    step='使用帮助与二维码图片识别';
    await click('我的身份');
    await click('备份与恢复帮助');
    await until(()=>q('[role=dialog]')?.textContent.includes('18 个中文助记词'),'我的身份帮助弹窗');
    await click('我知道了');
    const qrSrc=await until(()=>q('.identity img')?.getAttribute('src'),'生成身份二维码');
    const qrBin=atob(qrSrc.split(',')[1]);
    const qrFile=new File([Uint8Array.from(qrBin,c=>c.charCodeAt(0))],'card.png',{type:'image/png'});
    await click('U盘管理与同步');
    await click('同步帮助与流程');
    await until(()=>q('[role=dialog]')?.textContent.includes('归属盘'),'U盘帮助弹窗');
    await click('我知道了');
    await click('联系人与核验');
    await click('核验帮助');
    await until(()=>q('[role=dialog]')?.textContent.includes('verify.html'),'联系人帮助弹窗');
    await click('我知道了');
    await click('+ 导入名片');
    const fileInput=await until(()=>q('[role=dialog] input[type=file]'),'二维码上传框');
    const dt=new DataTransfer();
    dt.items.add(qrFile);
    fileInput.files=dt.files;
    fileInput.dispatchEvent(new Event('change',{bubbles:true}));
    await until(()=>!q('[role=dialog]')&&q('.identity-info')?.textContent.includes(myId.pk_fp),'jsQR 解码并导入二维码名片');
    observed.push('帮助弹窗与桌面端 jsQR 二维码图片识别导入通过');

    step='同节点 A→B 投递与助记词/ffkey 备份恢复';
    await click('锁定账号');await login('reader');
    await click('新建身份');
    await fill('[role=dialog] input','同节点收件分身');
    await click('保存身份');
    await until(()=>q('.identity h2')?.textContent==='同节点收件分身','reader 创建身份');
    const [readerId]=await invoke('identities');
    await click('锁定账号');await login('admin');
    await invoke('send_message',{sender:myId.pk_fp,kind:'DIRECT',recipient:JSON.stringify(readerId),subject:'同节点家书',text:'同机投递核对',attachments:[]});
    await click('传递报告');
    await until(()=>q('article').innerText.includes('同节点家书')&&q('article').innerText.includes('0/1'),'reader 锁定时不提前签收');
    await click('锁定账号');await login('reader');
    await click('收件箱');
    const sameNodeRow=await until(()=>[...document.querySelectorAll('.list button')].find(b=>b.textContent.includes('同节点家书')),'reader 收到同节点邮件');
    if(!sameNodeRow.classList.contains('unread'))throw Error('新邮件缺少未读标记');
    sameNodeRow.click();
    await until(()=>q('article .body')?.textContent.includes('同机投递核对')&&!sameNodeRow.classList.contains('unread'),'阅读后标记已读');
    await click('锁定账号');await login('admin');
    await click('传递报告');
    await until(()=>q('article').innerText.includes('1/1'),'reader 解锁收信后回执到达');
    observed.push('同节点 A→B 锁屏隔离与解锁投递签收、未读转已读通过');

    await click('锁定账号');await login('验收账号');
    await click('我的身份');
    const [backupTarget]=await invoke('identities');
    await click('备份密钥');
    await until(()=>document.querySelectorAll('.mnemonic-cell').length===18,'展示 18 词助记词');
    const mnemonic=[...document.querySelectorAll('.mnemonic-cell')].map(el=>el.textContent.replace(/^\d+\./,'').trim()).join(' ');
    await fill('[role=dialog] input[type=password]','rc1-backup-pw');
    await click('生成加密备份串');
    const ffkeyText=await until(()=>q('[role=dialog] textarea')?.value.startsWith('FFKEY31://')&&q('[role=dialog] textarea').value,'生成 ffkey');
    await click('我已妥善保存');
    await click('删除身份');
    await until(()=>q('[role=alertdialog]')?.textContent.includes('所有邮件数据'),'删除告警');
    await click('取消');
    if(!(await invoke('identities')).length)throw Error('取消后身份丢失');
    await click('删除身份');await click('确认永久删除');
    await until(async()=>!q('[role=alertdialog]')&&!(await invoke('identities')).length,'删除完成');
    await click('从备份恢复身份');
    await fill('[role=dialog] input','家庭私密号');
    await fill('[role=dialog] textarea',mnemonic);
    await click('确认恢复身份');
    await until(async()=>(await invoke('identities'))[0]?.pk_fp===backupTarget.pk_fp,'助记词恢复一致');
    await click('删除身份');await click('确认永久删除');
    await until(async()=>!q('[role=alertdialog]')&&!(await invoke('identities')).length,'二次删除完成');
    await click('从备份恢复身份');
    await click('.ffkey 加密备份');
    await fill('[role=dialog] textarea',ffkeyText);
    await fill('[role=dialog] input[type=password]','rc1-backup-pw');
    await click('确认恢复身份');
    await until(async()=>(await invoke('identities'))[0]?.pk_fp===backupTarget.pk_fp,'ffkey 恢复一致');
    observed.push('18 词助记词与 .ffkey 加密备份导出、身份删除告警与恢复闭环通过');
    await invoke('finish_acceptance',{passed:true,observations:observed});
  } catch(error) {
    observed.push(step+' · '+String(error));
    await invoke('finish_acceptance',{passed:false,observations:observed});
  }
}
