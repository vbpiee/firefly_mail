export type HelpTopic = 'identity' | 'contacts' | 'usb' | 'reports' | 'admin' | 'compose';

interface HelpGuide {
  title: string;
  intro: string;
  steps: { n: string; title: string; desc: string }[];
  tip: string;
}

const HELP_GUIDES: Record<HelpTopic, HelpGuide> = {
  identity: {
    title: '我的身份与密钥备份 · 使用帮助',
    intro:
      '在没有服务器和手机号的离线世界里，「身份密钥」就是您的数字身份证和邮箱钥匙。本地账号密码只负责解锁这台电脑，换电脑或重装系统必须靠备份找回身份。',
    steps: [
      {
        n: '1',
        title: '按用途创建分身',
        desc: '建议把「家庭私密号」和「社区公开号」分开创建。不同分身互相独立，防止社区陌生人把您的公开动态与家庭隐私关联起来。',
      },
      {
        n: '2',
        title: '新建后立即备份（非常重要）',
        desc: '点击身份卡片上的「备份密钥」，优先把 18 个中文助记词手抄在纸上；若使用 .ffkey 加密备份文件，须设置 ≥ 12 位强口令（Argon2id 64 MiB 加固）并妥善离线保管。',
      },
      {
        n: '3',
        title: '换新电脑时恢复身份',
        desc: '在新电脑登录自己的本地账号后，点击「从备份恢复身份」，输入 18 个中文助记词或导入 .ffkey 文件，即可继续解密旧 U 盘里的历史信件。',
      },
    ],
    tip: '⚠️ 重要提醒：助记词和 .ffkey 密钥备份只属于您自己，切勿发给别人、拍照乱存或上传互联网。注意：离线接力时发/收件人指纹、时间与邮件大小对中转节点和经手 U 盘可见，本系统保护的是正文密文而非通信关系匿名。如果在本机点「删除身份」，属于该身份的本机收件、已发送和草稿都会永久清空。',
  },
  contacts: {
    title: '联系人与当面核验 · 使用帮助',
    intro:
      '离线传信没有中心实名认证，别人可能起和您亲友一样的昵称。通过「短码 + 四个核验词」或离线扫码核验，就能确认对方确实是本人。',
    steps: [
      {
        n: '1',
        title: '添加联系人（三种方式）',
        desc: '① 在「公共广场」或收件箱读到邮件时，直接点「添加发件人为联系人（未核验）」；② 点击「+ 导入名片」上传对方名片二维码照片；③ 粘贴对方的 FFCARD:// 名片字符串。',
      },
      {
        n: '2',
        title: '线下见面或托人核验',
        desc: '与亲友见面时，可口头对照「短码（如 FH-K7M4-112A）+ 四个核验词」；也可以用手机浏览器离线打开分发包里的 verify.html 拍对方电脑二维码，得到 VRF 确认码（20 位 100-bit）或回传二维码。',
      },
      {
        n: '3',
        title: '在电脑确认升级为「已核验」',
        desc: '回到本页面选择该联系人：直接上传手机回传二维码照片自动核对，或输入 VRF 确认码 / 逐项解锁「短码与四个核验词」，确认后即升级为绿色「已当面核验」。',
      },
    ],
    tip: '💡 若遇到重名或同短码但公钥不同的新身份，界面会显示红色警示并保护您原先已核验的联系人，谨防冒充。',
  },
  usb: {
    title: 'U盘管理与同步 · 使用帮助',
    intro:
      '「萤火之光」靠 U 盘在各台电脑之间接力带信。系统会严格区分「您自己的盘（归属盘）」和「别人借来的盘（访客盘）」，不用担心把盘交给社区站时名单被乱改。',
    steps: [
      {
        n: '1',
        title: 'U 盘格式、初始化与绑定身份',
        desc: '跨系统首选 exFAT（骨干 U 盘禁止 NTFS，小盘可用 FAT32）。选盘后点「初始化 U 盘」（保留盘内原有其他文件）；若是萤火 U 盘，勾选本账号身份或同机已授权代收发身份，点「保存绑定」。',
      },
      {
        n: '2',
        title: '插盘后点击「双向同步」',
        desc: '平时拿到社区站或自己家电脑，选盘后点「双向同步」：系统会自动把别人寄给您的信收进本机、签好回执写回盘上，并把您待发的信写进 U 盘。',
      },
      {
        n: '3',
        title: '区分「归属盘」与「访客盘」（及同机委托）',
        desc: '只有创建它的电脑且本人账号解锁时才是「归属盘」（可签改绑定名单）；同机其他账号可在访客盘视图签名授权「委托此同机萤火 U 盘代收发」后由归属账号勾入名单，外人电脑一律只读原名单交换。',
      },
      {
        n: '4',
        title: '大盘分批与安全拔盘',
        desc: '若骨干 U 盘邮件很多，界面出现「继续同步剩余批次」按钮，继续点击直到提示完成；看到完成提示后再安全弹出 U 盘。即使中途意外拔盘，双代提交机制也会保住上一代旧数据。',
      },
    ],
    tip: '💡 公共邮件所有人都能收；加密私信只有收件人本人在电脑解锁登录后才能解密阅读并签发回执。核心家庭节点建议配置 2 块萤火 U 盘分别连接相邻骨干站以实现双归属冗余。',
  },
  reports: {
    title: '数据传递报告 · 使用帮助',
    intro:
      '离线传信靠物理接力，不可能像互联网一样瞬间提示“对方已读”。传递报告严格只展示您这台电脑已经核验到的真实证据。',
    steps: [
      {
        n: '1',
        title: '本地待发 → 已写入 U 盘',
        desc: '写好加密私信点发送后，信先加密存在本机「待发队列」；等您插盘同步并确认提交成功后，状态会变为「已写入 U 盘 · 回执未到」。',
      },
      {
        n: '2',
        title: '收件设备已确认接收（如 1/2）',
        desc: '收件人拿到盘并在自己电脑解锁登录、成功解密存入收件箱后，会生成签名回执再随 U 盘一路传回。只有回执回到您电脑并验签通过，计数才会增加。',
      },
      {
        n: '3',
        title: '同步流水日志',
        desc: '切换到「同步流水日志」可回看每次插盘新入池几封、已有几封、拒收原因（如 PoW 不足或黑名单）以及本账号实际新收到几封。',
      },
    ],
    tip: '💡 一封信寄给多位亲友时，如果其中 1 位先签收，中转站和 U 盘会继续保留密文，直到所有收件人都签收或邮件超过有效期。',
  },
  admin: {
    title: '节点管理（管理员） · 使用帮助',
    intro:
      '本机第一个创建的账号默认为管理员，可配置这台电脑在离线网络中扮演的角色及防垃圾邮件规则；普通家庭成员账号看不到此菜单。',
    steps: [
      {
        n: '1',
        title: '选择节点类型',
        desc: '普通家庭电脑保持「萤火节点」（只收发本机分身和公共邮件，省空间）；社区站电脑可切换为「骨干节点」（要求物理内存 ≥ 8 GB，全量接收并转发所有未签收邮件，配合已授权的骨干 U 盘使用）。',
      },
      {
        n: '2',
        title: '调节防 DoS 与空间配额',
        desc: '可设置单个发件人配额、单批及全局陌生人总量/空间上限（防 Sybil 洪泛）、萤火 U 盘预算（20–512 MiB）与骨干 U 盘预算（20 MiB–2 GiB，超限时按信任/轮询防饥饿淘汰）、PoW 难度及本机中转池总空间。',
      },
      {
        n: '3',
        title: '黑名单与管理员授权',
        desc: '将恶意刷屏者的 64 位完整指纹加入黑名单即可直接拒收；初始管理员还可把同机其他信任的本地账号设为管理员。',
      },
    ],
    tip: '⚠️ 未知盘自报「骨干 U 盘」不会触发全量导出，必须在「U盘管理与同步」里由管理员点击「授权骨干 U 盘」登记后才会全量交换。',
  },
  compose: {
    title: '写信与公共邮件 · 使用帮助',
    intro:
      '为防止把私密信件误留空收件人而发到公共广场，系统将「新建邮件（加密私信）」和「新建公共邮件」拆成了两个独立入口。',
    steps: [
      {
        n: '1',
        title: '新建加密私信（上限 20 MiB）',
        desc: '必须从联系人下拉框至少选择 1 位收件人（或粘贴对方 FFCARD:// 名片），标签会明确提示对方是「已核验」还是「未核验」。支持图片、音频、视频与文本附件。',
      },
      {
        n: '2',
        title: '新建公共邮件（上限 2 MiB）',
        desc: '收件人固定锁定为「Public」，发送后展示在「公共广场」，适合发布社区公告、寻人启事、医疗/物资互助。公共邮件为明文广播且禁止附带视频文件。',
      },
      {
        n: '3',
        title: '草稿与附件安全',
        desc: '写到一半可点「保存草稿」加密保存在本账号草稿箱；所有附件都会在发信前自动检查扩展名、文件头魔数和体积上限，自动拦截可执行程序与压缩包等高危格式。',
      },
    ],
    tip: '💡 跨骨干站或可能遇到中转站短时停机时，建议使用默认的 7 天（或 14 天）投递有效期，3 天仅适合同城低时延短平快沟通。如果收件人就是同一台电脑上的另一个身份，发送后系统也会写入本地待投递队列，对方解锁登录或同步后即可收到。',
  },
};

export function HelpButton({
  onClick,
  label = '使用帮助',
}: {
  onClick: () => void;
  label?: string;
}) {
  return (
    <button
      type="button"
      className="help-btn"
      data-label={label}
      onClick={onClick}
    >
      <span className="help-dot" aria-hidden="true">?</span>
      <span>{label}</span>
    </button>
  );
}

export function HelpModal({
  topic,
  onClose,
}: {
  topic: HelpTopic | null;
  onClose: () => void;
}) {
  if (!topic) return null;
  const g = HELP_GUIDES[topic];
  return (
    <div className="overlay" onClick={e => { if (e.target === e.currentTarget) onClose(); }}>
      <section className="card modal-wide" role="dialog" aria-modal="true" aria-labelledby="help-title">
        <div className="modal-head">
          <div className="modal-title-wrap">
            <span className="help-badge" aria-hidden="true">?</span>
            <h3 id="help-title">{g.title}</h3>
          </div>
          <button type="button" className="icon-close" aria-label="关闭帮助" onClick={onClose}>✕</button>
        </div>
        <p className="help-intro">{g.intro}</p>
        <div className="help-steps">
          {g.steps.map(s => (
            <div className="help-step" key={s.n}>
              <span className="help-step-num">{s.n}</span>
              <div>
                <strong>{s.title}</strong>
                <p>{s.desc}</p>
              </div>
            </div>
          ))}
        </div>
        <div className="help-tip">{g.tip}</div>
        <div className="modal-actions">
          <button type="button" className="primary" autoFocus onClick={onClose}>我知道了</button>
        </div>
      </section>
    </div>
  );
}
