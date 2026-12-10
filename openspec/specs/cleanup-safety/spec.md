# cleanup-safety Specification

## Purpose

定义清理的路径安全边界：清理只能发生在明确的允许范围内，任何越界、可疑或不可完整评估的路径都必须被拒绝，且拒绝原因要对用户可见。

## Requirements

### Requirement: 清理路径限制在允许根目录内
清理目标 MUST 位于允许的根目录之内：用户主目录与用户临时目录。目标 MUST NOT 等于允许根目录本身，也 MUST NOT 是主目录本身。任何不在允许根目录内的路径 MUST 被拒绝并给出原因。

#### Scenario: 主目录内缓存目录可清理
- **WHEN** 目标是 `~/Library/Caches/com.example.app`
- **THEN** 该路径通过校验
- **AND** 可进入执行计划

#### Scenario: 越界路径被拒绝
- **WHEN** 目标是 `/Applications/SomeApp.app` 或 `/System/Library/Caches`
- **THEN** 该路径被拒绝
- **AND** 界面说明该路径不在允许清理的范围内

### Requirement: 受保护路径不可清理
系统 MUST 维护受保护路径清单，至少包含：用户主目录本身、`~/Library`、`~/Documents`、`~/Desktop`、`~/Downloads`、`~/Library/Keychains`、iCloud 与第三方云盘同步目录、邮件与信息数据目录、照片图库、`~/.ssh`。目标命中受保护路径或其祖先时 MUST 被拒绝，MUST NOT 以「深度更深所以安全」为由放行。

#### Scenario: 受保护路径被拒绝
- **WHEN** 目标是 `~/Library` 或 `~/Documents/work`
- **THEN** 该路径被拒绝
- **AND** 界面显示被拒绝的具体路径与保护原因

#### Scenario: 云盘同步目录被拒绝
- **WHEN** 目标位于 iCloud Drive 或第三方云盘同步目录内
- **THEN** 该路径被拒绝
- **AND** 拒绝原因说明该目录与云端同步

### Requirement: 不安全的文件系统形态不可清理
目标为符号链接、跨卷挂载点、或位于扫描被标记为不完整的目录之下时 MUST NOT 被清理。清理执行前 MUST 重新校验目标的真实路径与所在卷，校验失败 MUST 跳过该项并记录原因。

#### Scenario: 符号链接被跳过
- **WHEN** 目标是一个指向允许范围之外的符号链接
- **THEN** 该项被跳过
- **AND** 结果中记录「符号链接不清理」

#### Scenario: 不完整扫描下的目录被跳过
- **WHEN** 目标所在目录在扫描时被标记为不完整
- **THEN** 该项不可清理
- **AND** 界面说明需要重新扫描以获得完整结果

### Requirement: 清理结果逐项可核对
清理 SHALL 返回逐项结果，区分成功、跳过与失败，并给出跳过或失败的原因。任一目标失败 MUST NOT 中止其余目标，也 MUST NOT 让整体结果被报告为全部成功。

#### Scenario: 部分目标失败
- **WHEN** 计划中的某个目标在移动时失败
- **THEN** 其余目标继续处理
- **AND** 结果中该目标标记为失败并附原因

#### Scenario: 全部成功
- **WHEN** 计划中所有目标都成功移入废纸篓
- **THEN** 结果报告成功条目数与释放空间
- **AND** 提示可从废纸篓恢复
### Requirement: 扫描只读且清理不触碰未选中路径
扫描过程 MUST 只读取文件系统元数据，MUST NOT 创建、修改、移动或删除任何文件。清理执行 MUST 只作用于执行计划中列出的路径，MUST NOT 递归处理计划之外的兄弟目录或父目录。

#### Scenario: 扫描不修改文件系统
- **WHEN** 一次磁盘扫描或缓存扫描完成
- **THEN** 被扫描目录的条目、大小与修改时间均未改变
- **AND** 不产生任何临时文件

#### Scenario: 清理不越出计划范围
- **WHEN** 执行计划包含 `~/Library/Caches/com.example.app`
- **THEN** 只移动该目录
- **AND** `~/Library/Caches` 下的其他目录保持原样

### Requirement: 单文件删除适用相同守卫
大文件视图的单文件删除 MUST 经过与目录清理相同的路径守卫：目标 MUST 位于允许根目录内、MUST NOT 命中受保护路径、MUST NOT 是符号链接或跨卷挂载点、MUST NOT 位于扫描不完整的目录下。校验失败的文件 MUST 被标记为不可删除并显示原因，MUST NOT 被勾选或执行。删除 MUST 移入废纸篓，MUST NOT 永久删除；执行前 MUST 重新校验真实路径与所在卷。

#### Scenario: 受保护路径下的大文件被拒绝
- **WHEN** 用户尝试删除 `~/Documents` 或 `~/Downloads` 下的大文件
- **THEN** 该项被标记为不可删除并显示受保护原因
- **AND** 不会被移入废纸篓

#### Scenario: 缓存目录下的大文件可删除
- **WHEN** 用户删除 `~/Library/Caches` 下的一个大文件
- **THEN** 该文件通过守卫校验并可进入删除计划
- **AND** 执行后被移入废纸篓，可从废纸篓恢复
