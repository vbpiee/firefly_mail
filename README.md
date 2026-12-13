# 萤火邮件 · M1–M2 验证项目

Rust 命令行程序，按 [v3.2 架构书](firefly_mail_architecture_v3.2.md) 验证一封双收件人家书的加密、持久入箱、签收、物理介质交换及回程。使用的是测试身份、测试口令与模拟时间，生成的数据仅供验证。

## 重跑家书

在 Rust 工具链及依赖就绪的电脑上，从项目根目录运行。下面的命令生成全新的本地目录；使用物理盘时，把最后一个参数换成已核对的测试卷上全新、专用的空目录。

```sh
cargo test --locked --release
cargo build --locked --release --bins
core2=$(mktemp -d)
target/release/family_letter "$core2"
```

程序创建独立的节点数据库，并在末行 JSON 给出它们的位置。两条路线共享同一封签名信和收件人，使用分别持久化的发件端状态。第二条路线只带回母亲的回执，推进测试时钟超过运输截止，再重开数据库查看历史。测试不必等待七天。

## 磁盘映像恢复

`media_image init DIR` 在专用空测试目录内建立含真实家书的首代。仅在可丢弃的映像上运行 `FIREFLY_MEDIA_PAUSE_BEFORE_COMMIT=1 media_image append DIR`。出现 `.firefly-ready` 时，候选代已包含母亲回执，当前提交指针仍指前代。在外部中断该映像并重新挂载；用 `media_image recover DIR` 核对实际代号、信件数和回执数，再用不含暂停变量的 `append` 重试。物理盘验证只进行正常交换。

[本次实测结果](validation/RESULTS.md)
