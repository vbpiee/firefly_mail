async function runAcceptance(fixture) {
  const observed = [];
  const rawInvoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
  const trace = msg => rawInvoke('trace_acceptance', { msg }).catch(() => {});
  const invoke = async (cmd, args) => {
    if (cmd !== 'trace_acceptance' && cmd !== 'sleep_ms') {
      window.__ff_in = 'invoke:' + cmd;
    }
    try {
      return await rawInvoke(cmd, args);
    } finally {
      if (cmd !== 'trace_acceptance' && cmd !== 'sleep_ms') {
        window.__ff_in = 'after:' + cmd;
      }
    }
  };
  const sleep = ms => rawInvoke('sleep_ms', { ms });
  const q = selector => document.querySelector(selector);
  const button = name => [...document.querySelectorAll('button')].find(b => (b.getAttribute('data-label') || b.textContent?.trim()) === name);
  let step = '打开桌面窗口';
  window.__ff_step = step;
  window.__ff_in = 'start';
  window.addEventListener('error', e => trace('window.error: ' + e.message));
  window.addEventListener('unhandledrejection', e => trace('unhandledrejection: ' + String(e.reason)));
  async function until(read, description) {
    window.__ff_step = step;
    window.__ff_in = 'until:' + description;
    const start = Date.now();
    const end = start + 20000;
    let warned = false;
    do {
      const value = await read();
      if (value) return value;
      if (!warned && Date.now() - start > 3000) {
        warned = true;
        trace('waiting >3s: ' + step + ' / ' + description);
      }
      await sleep(50);
    } while (Date.now() < end);
    throw Error(step + ' / ' + description + ' / ' + document.body.innerText);
  }
  async function click(name) { window.__ff_in = 'click:' + name; (await until(() => button(name), name)).click(); await sleep(70); }
  async function fill(selector, value) {
    window.__ff_in = 'fill:' + selector;
    const el = await until(() => q(selector), selector);
    const prototype = Object.getPrototypeOf(el);
    Object.getOwnPropertyDescriptor(prototype, 'value').set.call(el, String(value));
    el.dispatchEvent(new Event(el.tagName === 'SELECT' ? 'change' : 'input', {bubbles:true}));
    await sleep(50);
  }
  async function login(name) {
    trace('login: ' + name + ' (' + step + ')');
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
    trace('pick: ' + name + ' (' + step + ')');
    await invoke('fixture_picker',{name});
    await click('选择 U 盘…');
    await until(()=>!q('article fieldset')?.disabled,'选盘完成');
  }
  async function receive(media, expected) {
    trace('receive: ' + media + ' (' + step + ')');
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
    step='登录页项目简介、使用协议勾选与注册密码确认'; trace(step);
    await click('项目简介');
    await until(()=>q('[role=dialog]')?.textContent.includes('1.0.2') && q('[role=dialog]')?.textContent.includes('PolyForm Noncommercial 1.0.0') && q('[role=dialog]')?.textContent.includes('愿「萤火之光」伴你身边，希望永在！'),'登录页项目简介弹窗');
    await click('关闭');
    await click('创建账号');
    if(!button('确认创建')?.disabled) throw Error('未勾选使用协议时不应允许创建账号');
    await click('《使用协议与免责声明》');
    await until(()=>q('[role=dialog]')?.textContent.includes('PolyForm Noncommercial 1.0.0') && q('[role=dialog]')?.textContent.includes('开发者不承担任何责任'),'使用协议与免责声明弹窗');
    await click('关闭');
    q('#agree-terms-checkbox').click();
    await until(()=>!button('确认创建')?.disabled,'勾选使用协议后启用确认创建');
    await fill('.login input[list]','验收账号');
    await fill('input[type=password]','12345');
    await fill('.login-card > label:last-of-type input','12345');
    await click('确认创建');
    await until(()=>q('.error')?.textContent.includes('8 个字符'),'拒绝短密码');
    await fill('input[type=password]','12345678');
    await fill('.login-card > label:last-of-type input','12345678');
    await click('确认创建');
    await until(()=>q('.error')?.textContent.includes('弱口令'),'拒绝常见弱口令');
    await fill('input[type=password]','fixture-only');
    await fill('.login-card > label:last-of-type input','wrong-password');
    await click('确认创建');
    await until(()=>q('.error')?.textContent.includes('不一致'),'密码不一致');
    if((await invoke('accounts')).includes('验收账号'))throw Error('错误密码创建了账号');
    await fill('.login-card > label:last-of-type input','fixture-only');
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
    step='管理员设置'; trace(step);
    await click('节点管理');
    const defaults = {
      direct_limit: 50,
      public_limit: 5,
      cold_limit: 15,
      pow_bits: 20,
      usb_payload_bytes: 268435456,
      core_usb_payload_bytes: 2147483648,
    };
    for(const [key,v] of Object.entries(defaults)) {
      await until(() => q('[name='+key+']')?.value === String(v),key);
    }
    observed.push('默认值 · DIRECT 50 / PUBLIC 5 / 冷启动 15 / PoW 20 / 萤火 U 盘 256 MiB / 骨干 U 盘 2 GiB');
    step='节点角色';
    await fill('article select','CORE_NODE');
    await until(()=>q('[role=alertdialog]')?.textContent.includes('至少 8 GB 物理内存') && q('[role=alertdialog]')?.textContent.includes('2 GiB'),'切换骨干节点内存与磁盘要求确认弹窗');
    await click('取消');
    if(await invoke('get_role')!=='FIREFLY_NODE') throw Error('取消确认后角色不应变更');
    await fill('article select','CORE_NODE');
    await until(()=>q('[role=alertdialog]'),'再次弹出骨干节点确认框');
    await click('了解要求，确认切换为骨干节点');
    await until(asyncRole,'骨干节点');
    function asyncRole(){ return q('article select').value === 'CORE_NODE'; }
    if(await invoke('get_role')!=='CORE_NODE') throw Error('角色保存失败');
    await fill('article select','FIREFLY_NODE');
    if(await invoke('get_role')!=='FIREFLY_NODE') throw Error('角色恢复失败');
    observed.push('节点角色 · 骨干节点 8 GB 内存提示弹窗（取消保护与确认切换）及萤火节点双向切换成功');
    step='骨干 U 盘登记';
    await click('U盘管理与同步');
    await pick('backbone');
    await click('接收邮件');
    await until(()=>q('article .error')?.textContent.includes('尚未授权'),'未授权骨干 U 盘');
    await click('授权骨干 U 盘');
    await until(()=>q('article pre')?.textContent.includes('已授权骨干 U 盘'),'骨干 U 盘登记');
    await click('双向同步');
    await until(()=>q('article pre')?.textContent.includes('第 2 代') && q('article pre')?.textContent.includes('发送 ') && q('article pre')?.textContent.includes('接收 '),'已授权骨干 U 盘写回');
    observed.push('骨干 U 盘 · 登记前接收被拒；登记后双向同步发布第 2 代并显示发送/接收计数');
    step='非法黑名单指纹';
    await policy({banned:'1234'},'核对');
    observed.push('短指纹保存被拒绝');
    await policy({direct_limit:1,public_limit:1,banned:fixture.banned});
    step='混合定向批次';
    await receive('mixed',['新入池 2，已在池 0，拒收 2','加密私信配额 1','黑名单 1','本账号新收 2']);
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
    await receive('public',['新入池 0，已在池 2，拒收 1','公共邮件配额 1']);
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
    if(button('授权骨干 U 盘')) throw Error('普通账号可见管理入口');
    await denied('authorize_core',{path:fixture.media+'/backbone'},'authentication');
    await denied('usb_receive',{path:fixture.media+'/backbone'},'管理员');
    await click('传递报告');
    await until(()=>q('article').innerText.includes('暂无记录'),'普通账号报告');
    observed.push('普通账号 · 无节点管理及骨干 U 盘授权按钮；后端拒绝读取/更改准入设置及更改角色；本人报告为空');
    await click('锁定账号');
    await login('admin');
    await click('节点管理');
    await until(()=>q('[name=banned]')?.value===fixture.banned,'封禁设置持久化');
    if (JSON.stringify(saved)!==JSON.stringify(await invoke('get_policy')) || await invoke('get_role')!=='FIREFLY_NODE') throw Error('普通账号改动了设置');
    await click('传递报告');
    await until(()=>q('article').innerText.includes('空间配额 3'),'报告持久化');
    observed.push('管理员重新登录 · 指纹及全部配额保持一致，传递报告可回看');
    step='私信与公共邮件'; trace(step);
    await click('新建邮件');
    if(!button('发送').disabled || !q('#address-search'))throw Error('空收件人仍可发送');
    if(!q('.capacity-bar-wrap')?.textContent.includes('MiB') || !button('录制视频')) throw Error('写信页缺少剩余 MiB 空间或录制视频按钮');
    await click('录制视频');
    await until(()=>button('切换摄像头') && q('[role=dialog]')?.textContent.includes('录制加密视频'),'打开音视频录制弹窗');
    await click('切换摄像头');
    await until(()=>q('.recorder-stage-audio') && q('[aria-label="选择摄像头"]')?.disabled,'手动关闭摄像头切换至纯音频录制模式');
    await click('取消');
    await until(()=>!q('.modal-video'),'关闭录制弹窗');
    if(!q('.ttl-select-wrap select')) throw Error('写信页缺少投递有效期选择');
    const [myId]=await invoke('identities');
    await denied('send_message',{sender:myId.pk_fp,recipient:'',subject:'',text:'test',kind:'DIRECT'},'加密私信须选择收件人');
    await click('新建公共邮件');
    if(!q('.public-address')?.textContent.includes('Public')||q('#address-search'))throw Error('公共收件人未固定');
    if(q('.public-address').textContent.includes('防留空误发'))throw Error('Public 旁仍存在多余括号提示');
    if(button('录制视频')) throw Error('公共邮件不应显示录制视频按钮');
    await click('公共广场');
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

    step='使用帮助与二维码图片识别'; trace(step);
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

    step='同节点 A→B 投递与助记词/ffkey 备份恢复'; trace(step);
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
    await until(()=>q('article').innerText.includes('同节点家书') && q('.delivery-chip.ok')?.textContent.includes('收件设备已确认接收 · '),'reader 解锁收信后回执及确认时间到达');
    await fill('[aria-label="筛选投递状态"]','pending');
    await until(()=>!q('.delivery-chip.ok'),'传递报告筛选待发生效');
    await fill('[aria-label="筛选投递状态"]','confirmed');
    await until(()=>q('.delivery-chip.ok') && q('article').innerText.includes('同节点家书'),'传递报告筛选已确认生效');
    await fill('[aria-label="筛选投递状态"]','all');
    await click('已发送');
    const sentRow = await until(()=>[...document.querySelectorAll('.list button')].find(b=>b.textContent.includes('同节点家书')),'已发送邮件列表');
    sentRow.click();
    await until(()=>q('.delivery-chip.ok')?.textContent.includes('收件设备已确认接收 · '),'已发送邮件详情展示具体确认收件时间');
    observed.push('同节点 A→B 锁屏隔离、传递报告筛选与已发送/报告确认时间展示通过');

    step='附件预览、回复引用、联系人核验历史与显示安全设置'; trace(step);
    const toB64Url = arr => btoa(Array.from(arr, b => String.fromCharCode(b)).join('')).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
    // Valid 1x1 PNG
    const pngBytes = new Uint8Array([
      137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,
      0,0,0,13,73,68,65,84,120,156,99,96,248,15,4,0,9,251,3,253,167,90,174,104,0,0,0,0,73,69,78,68,174,66,96,130
    ]);
    // Valid minimal PCM WAV (RIFF + WAVE)
    const wavBytes = new Uint8Array([
      82,73,70,70,44,0,0,0,87,65,86,69,102,109,116,32,16,0,0,0,1,0,1,0,64,31,0,0,64,31,0,0,1,0,8,0,
      100,97,116,97,8,0,0,0,128,128,128,128,128,128,128,128
    ]);
    // Valid MP4 ftyp header (matches protocol.rs video/mp4 magic bytes)
    const mp4Bytes = new Uint8Array([
      0,0,0,24,102,116,121,112,105,115,111,109,0,0,2,0,105,115,111,109,105,115,111,50
    ]);
    await invoke('send_message',{
      sender: myId.pk_fp,
      kind: 'DIRECT',
      recipient: JSON.stringify(readerId),
      subject: '多媒体附件与引用核对',
      text: '正文第一行\n正文第二行',
      attachments: [
        { filename: 'photo.png', mime_type: 'image/png', size_bytes: pngBytes.length, data_b64: toB64Url(pngBytes) },
        { filename: 'voice.wav', mime_type: 'audio/wav', size_bytes: wavBytes.length, data_b64: toB64Url(wavBytes) },
        { filename: 'clip.mp4', mime_type: 'video/mp4', size_bytes: mp4Bytes.length, data_b64: toB64Url(mp4Bytes) },
      ],
    });
    await click('锁定账号');await login('reader');
    await click('收件箱');
    const mediaRow = await until(()=>[...document.querySelectorAll('.list button')].find(b=>b.textContent.includes('多媒体附件与引用核对')),'reader 收到多媒体邮件');
    mediaRow.click();
    await until(()=>q('.attachments-section img')?.getAttribute('src')?.startsWith('blob:') && q('.attachments-section audio')?.getAttribute('src')?.startsWith('blob:'),'图片和音频内嵌预览');
    if(!q('.attachments-section')?.textContent.includes('MiB')) throw Error('附件大小未以 MiB 显示');
    await click('查看大图');
    await until(()=>q('[role=dialog] img'),'打开图片大图预览');
    await click('放大图片');
    await until(()=>q('.zoom-readout')?.textContent==='125%','图片放大至 125%');
    await click('⛶ 全屏');
    await until(()=>q('.modal-fullscreen'),'图片预览切换全屏');
    await click('关闭');
    await click('▶ 播放视频');
    await until(()=>q('[role=dialog] video')?.getAttribute('src')?.startsWith('blob:'),'弹窗播放视频');
    await click('⛶ 全屏');
    await until(()=>q('.modal-fullscreen'),'视频弹窗切换全屏');
    await click('退出全屏');
    await click('关闭');
    await click('添加发件人为联系人（未核验）');
    await until(()=>!button('添加发件人为联系人（未核验）') && q('.mail-meta')?.textContent.includes('! 未核验'),'导入发件人为未核验联系人');
    await click('回复发件人');
    const draftReplyText = await until(()=>q('.message-editor')?.value,'进入回复编辑页');
    if(!draftReplyText.includes('原始邮件') || !draftReplyText.includes('正文第一行')) throw Error('回复未带出原邮件历史：'+draftReplyText);
    // Test ComposerAttachmentPreview for image & video files before sending
    const compFileInput = await until(()=>q('.composer-footer input[type=file]'),'写信页附件选择框');
    const compDt = new DataTransfer();
    compDt.items.add(new File([pngBytes], 'comp-photo.png', { type: 'image/png' }));
    compDt.items.add(new File([mp4Bytes], 'comp-clip.mp4', { type: 'video/mp4' }));
    compFileInput.files = compDt.files;
    compFileInput.dispatchEvent(new Event('change', { bubbles: true }));
    await until(()=>q('.composer-attachments img')?.getAttribute('src')?.startsWith('blob:') && q('.composer-attachments')?.textContent.includes('comp-clip.mp4'),'写信页直接渲染图片与视频附件预览');
    await click('查看大图');
    await until(()=>q('[role=dialog] img'),'写信页打开图片预览弹窗');
    await click('关闭');
    await click('▶ 播放视频');
    await until(()=>q('[role=dialog] video')?.getAttribute('src')?.startsWith('blob:'),'写信页打开视频播放弹窗');
    await click('关闭');
    q('button[aria-label="移除 comp-clip.mp4"]').click();
    q('button[aria-label="移除 comp-photo.png"]').click();
    await until(()=>!q('.composer-attachments'),'写信页移除已选附件');

    await click('联系人与核验');
    const idCardEl = await until(()=>q('.identity'),'联系人离线名片码区');
    const idPanelEl = q('.identity-card-panel');
    const idFooterEl = q('.identity-card-footer');
    if(!idPanelEl || !idFooterEl || !(idPanelEl.compareDocumentPosition(idFooterEl) & Node.DOCUMENT_POSITION_FOLLOWING) || !q('.identity-card-footer textarea')) {
      throw Error('名片布局不正确：离线核验名片与按钮应位于底部左对齐 footer');
    }
    const remarksEl = await until(()=>q('[data-section="contact-remarks"]'),'联系人个人备注区');
    const verifyEl = await until(()=>q('[data-section="contact-verify"]'),'联系人线下核验区');
    if(!(idCardEl.compareDocumentPosition(remarksEl) & Node.DOCUMENT_POSITION_FOLLOWING) || !(remarksEl.compareDocumentPosition(verifyEl) & Node.DOCUMENT_POSITION_FOLLOWING)) {
      throw Error('联系人右栏布局顺序不正确：应为 离线名片码 -> 个人备注 -> 线下核验');
    }
    if(!button('确认已当面核验')?.disabled || !button('VRF 确认码核验')?.disabled || !button('确认二维码核验')?.disabled) {
      throw Error('核验确认按钮初始未处于禁用防误点状态');
    }
    const way3Title = q('[data-verify-method="in-person"] strong')?.textContent || '';
    if(!way3Title.includes('方式三 · 当面核对短码与四个核验词') || way3Title.includes('防误点校验')) {
      throw Error('方式三标题不符合 rc1.5 规范：' + way3Title);
    }
    const verifyRows = [...document.querySelectorAll('[data-verify-method="in-person"] .verify-row')];
    if(verifyRows.length !== 2 || verifyRows[0].querySelector('.verify-row-label')?.textContent?.trim() !== '短码' || verifyRows[1].querySelector('.verify-row-label')?.textContent?.trim() !== '核验词') {
      throw Error('方式三双行布局不正确：应分为「短码」与「核验词」两行');
    }
    const pills = [...document.querySelectorAll('[data-verify-method="in-person"] .verify-pill')];
    if(pills.length !== 5) throw Error('当面核验防误点解锁项数量应为 5（短码 + 4 词），实际：' + pills.length);
    if(pills.some(p => p.textContent.includes('短码 ·') || p.textContent.includes('词1 ·'))) {
      throw Error('方式三锁标项内不应保留「短码 ·」或「词1 ·」冗余前缀');
    }
    for(let idx = 0; idx < 4; idx++) pills[idx].click();
    await sleep(50);
    if(!button('确认已当面核验')?.disabled) throw Error('仅解锁 4/5 项时不应允许提交当面核验');
    pills[4].click();
    await until(()=>!button('确认已当面核验')?.disabled,'全部 5 项解锁后启用确认已当面核验');
    await click('确认已当面核验');
    await until(()=>q('[data-section="contact-verify"]')?.innerText.includes('已当面核验 · 核验历史') && !q('[data-verify-method="in-person"]'),'已核验隐藏输入框并展示核验历史');

    // Unverify then verify Way 2 (20-char 100-bit VRF code with dedicated confirm button; reject legacy 12-char)
    await click('取消核验');
    await click('确认取消核验');
    await until(()=>q('[data-verify-method="code"]'),'取消核验后恢复独立核验区');
    await fill('[aria-label="VRF 确认码"]', 'VRF-0000-0000-0000');
    await click('VRF 确认码核验');
    await until(()=>q('.error')?.textContent.includes('VRF 确认码不匹配'),'错误或旧版 12 位确认码被拒');
    const [activeContact] = await invoke('contact_list');
    const vBytes = new Uint8Array([...new TextEncoder().encode('FF_VERIFY31\0'), ...activeContact[0].pk_fp.match(/../g).map(h=>parseInt(h,16))]);
    const vDigest = new Uint8Array(await crypto.subtle.digest('SHA-256', vBytes));
    const vBits = Array.from(vDigest, b => b.toString(2).padStart(8, '0')).join('').slice(0, 100);
    const vCode = 'VRF-' + vBits.match(/.{5}/g).map(b => '0123456789ABCDEFGHJKMNPQRSTVWXYZ'[parseInt(b, 2)]).join('').match(/.{4}/g).join('-');
    await fill('[aria-label="VRF 确认码"]', vCode);
    await click('VRF 确认码核验');
    await until(()=>q('[data-section="contact-verify"]')?.innerText.includes('已当面核验 · 核验历史'),'VRF 确认码独立确认升级核验');

    // Unverify then verify Way 1 (QR photo staged check + dedicated confirm button)
    await click('取消核验');
    await click('确认取消核验');
    const verifyQrSrc = await until(()=>q('.identity img')?.getAttribute('src'),'读取联系人名片二维码');
    const verifyQrBin = atob(verifyQrSrc.split(',')[1]);
    const verifyQrFile = new File([Uint8Array.from(verifyQrBin, c => c.charCodeAt(0))], 'verify-card.png', { type: 'image/png' });
    const verifyQrInput = await until(()=>q('[data-verify-method="qr"] input[type=file]'),'二维码核验上传框');
    const vDt = new DataTransfer();
    vDt.items.add(verifyQrFile);
    verifyQrInput.files = vDt.files;
    verifyQrInput.dispatchEvent(new Event('change', { bubbles: true }));
    await until(()=>q('.qr-match-banner.ok') && !button('确认二维码核验')?.disabled,'上传匹配二维码仅先展示比对结果并不自动提交');
    if(!q('[data-verify-method="qr"]')) throw Error('上传二维码未点击确认前不应完成核验');
    await click('确认二维码核验');
    await until(()=>q('[data-section="contact-verify"]')?.innerText.includes('已当面核验 · 核验历史'),'点击确认二维码核验完成升级');

    await click('取消核验');
    await click('确认取消核验');
    await until(()=>q('[data-verify-method="in-person"]') && q('[data-section="contact-verify"]')?.innerText.includes('取消核验'),'取消核验后恢复输入框并记录完整核验历史');
    await click('显示与安全设置');
    await click('🌙 夜晚模式');
    await click('超大');
    await fill('article select','30');
    await until(()=>document.documentElement.dataset.theme==='dark' && document.documentElement.dataset.fontSize==='xlarge','应用夜晚模式与超大字号');
    await click('锁定账号');await login('reader');
    if(document.documentElement.dataset.theme!=='dark' || document.documentElement.dataset.fontSize!=='xlarge') throw Error('主题或超大字号未持久化');
    await click('显示与安全设置');
    if(q('article select')?.value!=='30') throw Error('自动锁屏设置未持久化');
    await click('☀️ 浅色模式');
    await click('中（默认）');
    await fill('article select','15');

    // Verify sidebar footer buttons (version/about + terms modal, static lines removed)
    if(!q('.version-btn')?.textContent.includes('1.0.2')) throw Error('左下角版本号未显示 1.0.2');
    const sidebarFootText = q('.sidebar-foot')?.textContent || '';
    if(sidebarFootText.includes('全离线本地加密存储') || sidebarFootText.includes('协议 ffusb/3.1')) {
      throw Error('左下角不应再展示静态协议/存储说明文字');
    }
    await click('项目简介');
    await until(()=>q('[role=dialog]')?.textContent.includes('PolyForm Noncommercial 1.0.0') && q('[role=dialog]')?.textContent.includes('愿「萤火之光」伴你身边，希望永在！'),'左下角版本号弹窗展示项目简介');
    await click('关闭');
    await click('使用协议与免责声明');
    await until(()=>q('[role=dialog]')?.textContent.includes('PolyForm Noncommercial 1.0.0') && q('[role=dialog]')?.textContent.includes('开发者不承担任何责任'),'左下角打开使用协议与免责声明弹窗');
    await click('关闭');
    await click('新建身份');
    await fill('[role=dialog] input','同账号分身二');
    await click('保存身份');
    await until(async()=>(await invoke('identities')).length===2,'创建同账号第二个身份');
    const readerIds = await invoke('identities');
    const idOne = readerIds.find(i=>i.pk_fp===readerId.pk_fp);
    const idTwo = readerIds.find(i=>i.pk_fp!==readerId.pk_fp);
    await invoke('send_message',{sender:idTwo.pk_fp,kind:'DIRECT',recipient:JSON.stringify(idOne),subject:'同账号互发测试',text:'同账号双身份互发回复核对',ttlDays:3,attachments:[]});
    await click('收件箱');
    const selfMutualRow = await until(()=>[...document.querySelectorAll('.list button')].find(b=>b.textContent.includes('同账号互发测试')),'同账号双身份互发收件');
    selfMutualRow.click();
    await until(()=>button('回复发件人'),'同账号不同身份互发显示回复按钮');
    if(button('添加发件人为联系人（未核验）')) throw Error('不应提示导入自己的分身为联系人');
    await click('回复发件人');
    await until(()=>q('.composer select')?.value===idOne.pk_fp && q('.recipient-chip')?.textContent.includes('同账号分身二'),'回复自动选用原收件分身并带出原发件人');
    await click('返回邮箱');
    await fill('#active-sender-select', idTwo.pk_fp);
    const filterBox = await until(()=>q('input[aria-label="仅显示当前身份邮件"]'),'身份筛选勾选框');
    filterBox.click();
    await until(()=>![...document.querySelectorAll('.list button')].some(b=>b.textContent.includes('同账号互发测试')),'按身份二筛选隐藏发给身份一的邮件');
    await fill('#active-sender-select', idOne.pk_fp);
    await until(()=>[...document.querySelectorAll('.list button')].some(b=>b.textContent.includes('同账号互发测试')),'切回身份一显示发给身份一的邮件');
    filterBox.click();
    observed.push('图片缩放全屏/视频全屏、回复带出历史、同账号互发可回复与身份筛选、夜晚模式/超大字号/自动锁屏及项目简介弹窗通过');

    step='助记词/ffkey 备份恢复、个人盘待发队列与登录防爆破'; trace(step);
    await click('锁定账号');await login('验收账号');
    await click('我的身份');
    const [backupTarget]=await invoke('identities');
    await click('备份密钥');
    await until(()=>document.querySelectorAll('.mnemonic-cell').length===18,'展示 18 词助记词');
    const mnemonic=[...document.querySelectorAll('.mnemonic-cell')].map(el=>el.textContent.replace(/^\d+\./,'').trim()).join(' ');
    await fill('[role=dialog] input[type=password]','short-pw');
    await sleep(30);
    if(!button('生成加密备份串')?.disabled) throw Error('低于 12 位备份口令不应允许生成 .ffkey');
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

    // Re-bind blank USB to restored identity and test personal USB clearing outbox.
    await click('U盘管理与同步');
    await pick('blank');
    const rebindCheck = await until(()=>q('article input[type=checkbox]'),'个人盘绑定框');
    if(!rebindCheck.checked) rebindCheck.click();
    await click('保存绑定');
    await until(()=>q('article pre')?.innerText.includes('已保存'),'个人盘重绑保存');
    await invoke('send_message',{
      sender: backupTarget.pk_fp,
      kind: 'DIRECT',
      recipient: JSON.stringify(readerId),
      subject: '个人盘待发测试',
      text: '同步自己个人盘后应消除待发队列',
      attachments: [],
    });
    await click('待发队列');
    await until(()=>[...document.querySelectorAll('.list button')].some(b=>b.textContent.includes('个人盘待发测试')),'私信进入待发队列');
    await click('U盘管理与同步');
    await pick('blank');
    await click('双向同步');
    await until(()=>/已提交第 \d+ 代，发送 [1-9]\d* 封，接收 0 封/.test(q('article pre')?.innerText || ''),'个人盘双向同步展示非零发送与接收封数');
    await click('待发队列');
    await until(()=>![...document.querySelectorAll('.list button')].some(b=>b.textContent.includes('个人盘待发测试')),'个人盘同步后移出待发队列');
    observed.push('个人盘同步发信后正确清出待发队列');

    // Same-machine Firefly USB delegation (方案 A): admin grants delegation on 验收账号's blank USB, owner saves binding.
    step='同机萤火 U 盘委托绑定'; trace(step);
    await click('锁定账号');
    await login('admin');
    await click('U盘管理与同步');
    await pick('blank');
    await until(()=>q('article')?.innerText.includes('委托此同机萤火 U 盘代收发我的身份'),'同机访客识别归属盘委托入口');
    await click('授权代收发');
    await until(()=>button('撤销授权') && q('article')?.innerText.includes('已授权此盘代收发'),'admin 授权委托代收发');
    await click('锁定账号');
    await login('验收账号');
    await click('U盘管理与同步');
    await pick('blank');
    await until(()=>q('article')?.innerText.includes('同机其他账号已授权代收发的身份') && q('article')?.innerText.includes('账号 admin 已授权'),'归属账号识别已签名的委托身份');
    const delegateCheck = [...document.querySelectorAll('article input[type=checkbox]')].find(c => !c.checked);
    if(!delegateCheck) throw Error('未找到同机委托身份复选框');
    delegateCheck.click();
    await click('保存绑定');
    await until(()=>q('article pre')?.innerText.includes('已保存'),'保存委托身份绑定');
    if(document.querySelectorAll('article input[type=checkbox]:checked').length !== 2) {
      throw Error('萤火 U 盘应同时绑定本账号与委托身份');
    }
    observed.push('同机萤火 U 盘双向签名授权与代收发绑定保存通过');

    // Account login password change test on 验收账号.
    step='修改登录密码'; trace(step);
    await click('显示与安全设置');
    await fill('form.policy label:nth-of-type(1) input', 'wrong-current');
    await fill('form.policy label:nth-of-type(2) input', 'Rc15Pass#2026');
    await fill('form.policy label:nth-of-type(3) input', 'Rc15Pass#2026');
    await click('更新登录密码');
    await until(()=>q('.error')?.textContent.includes('当前密码不正确'),'错误当前密码被拒绝');
    await fill('form.policy label:nth-of-type(1) input', 'fixture-only');
    await fill('form.policy label:nth-of-type(2) input', 'Rc15Pass#2026');
    await fill('form.policy label:nth-of-type(3) input', 'Rc15Pass#2026');
    await click('更新登录密码');
    await until(()=>q('output[role=status]')?.textContent.includes('登录密码已更新'),'成功更新登录密码');
    await click('锁定账号');
    await fill('.login input[list]', '验收账号');
    await fill('input[type=password]', 'fixture-only');
    await click('登录');
    await until(()=>q('.error')?.textContent.includes('账号或密码错误'),'修改密码后旧密码失效');
    await fill('.login input[list]', '验收账号');
    await fill('input[type=password]', 'Rc15Pass#2026');
    await click('登录');
    await until(()=>button('锁定账号'),'使用新密码登录成功');
    observed.push('修改登录密码（错误当前口令拒绝、旧口令失效、新口令解锁主密钥）通过');

    // Brute-force login cooldown test on 验收账号 (isolated from admin).
    await click('锁定账号');
    for (let i = 1; i <= 3; i++) {
      await fill('.login input[list]', '验收账号');
      await fill('input[type=password]', 'wrong-attempt-' + i);
      await click('登录');
      await until(()=>q('.error')?.textContent.includes('账号或密码错误'),'错误尝试 '+i);
    }
    await fill('.login input[list]', '验收账号');
    await fill('input[type=password]', 'wrong-attempt-4');
    await click('登录');
    await until(()=>q('.login-cooldown') && button('登录')?.disabled,'第 4 次失败触发 5 秒防爆破冷却');
    // Verify admin account is unaffected by 验收账号's cooldown.
    await login('admin');
    await click('锁定账号');
    await fill('.login input[list]', '验收账号');
    await sleep(300);
    await until(()=>!q('.login-cooldown') && !button('登录')?.disabled,'等待 5 秒冷却结束');
    await fill('.login input[list]', '验收账号');
    await fill('input[type=password]', 'Rc15Pass#2026');
    await click('登录');
    await until(()=>button('锁定账号'),'冷却后重新登录');
    await until(()=>q('.toast')?.textContent.includes('4 次失败'),'登录后弹出异常尝试提醒');
    observed.push('登录渐进防爆破冷却（隔离账号）及登录后安全提醒通过');
    await invoke('finish_acceptance',{passed:true,observations:observed});
  } catch(error) {
    observed.push(step+' · '+String(error));
    await invoke('finish_acceptance',{passed:false,observations:observed});
  }
}
