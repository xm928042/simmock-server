/**
 * 04 图标兼容层。
 *
 * 模板里原有的 `<el-icon><Delete /></el-icon>`、`:icon="Search"`、
 * `<component :is="VideoPlay" />`、`h(DocumentCopy)` 都不需要改写法，
 * 只要把 import 源从 `@element-plus/icons-vue` 换成 `@/components/icons`，
 * 渲染的就已经是 04 薄雾双调。
 *
 * 每个导出都只是「绑定了一个 name 的 SIcon」，没有第二份几何。
 */
import { defineComponent, h } from 'vue'
import SIcon from './SIcon.vue'
import type { IconName } from './paths'

export { default as SIcon } from './SIcon.vue'
export { default as BrandMark } from './BrandMark.vue'
export type { IconName } from './paths'

function make(name: IconName) {
  return defineComponent({
    name: 'SIcon' + name.replace(/(^|-)([a-z])/g, (_, __, c: string) => c.toUpperCase()),
    setup: () => () => h(SIcon, { name }),
  })
}

export const ArrowDown = make('chevron-down')
export const ArrowDownBold = make('arrow-down')
export const ArrowLeft = make('arrow-left')
export const ArrowRight = make('chevron-right')
export const ArrowUpBold = make('arrow-up')
export const Aim = make('target')
export const Api = make('api')
export const Assets = make('assets')
export const Audit = make('audit')
export const Brush = make('brush')
export const ChatDotRound = make('chat')
export const ChatLineSquare = make('chat')
export const Check = make('check')
export const CircleCheck = make('circle-check')
export const CircleCheckFilled = make('circle-check')
export const CircleClose = make('circle-close')
export const Clock = make('clock')
export const Close = make('close')
export const Coin = make('coin')
export const Collection = make('collection')
export const Connection = make('connection')
export const CopyDocument = make('copy')
export const Cpu = make('chip')
export const DataLine = make('line-chart')
export const Delete = make('trash')
export const Document = make('document')
export const DocumentAdd = make('document-add')
export const DocumentCopy = make('copy')
export const Download = make('download')
export const Edit = make('pencil')
export const EditPen = make('pencil')
export const Expand = make('chevron-right')
export const Finished = make('check')
export const Fold = make('chevron-left')
export const Folder = make('folder')
export const FolderAdd = make('folder-add')
export const FullScreen = make('fullscreen')
export const Grid = make('project')
export const InfoFilled = make('info')
export const Key = make('key')
export const Link = make('link')
export const Loading = make('loading')
export const Location = make('location')
export const Logs = make('logs')

export const Lock = make('lock')
export const MagicStick = make('ai')
export const Menu = make('menu')
export const Monitor = make('monitor')
export const Moon = make('moon')
export const MoreFilled = make('more')
export const Operation = make('gear')
export const Picture = make('image')
export const Pin = make('pin')
export const Plus = make('plus')
export const Promotion = make('send')
export const QuestionFilled = make('help')
export const Reading = make('book')
export const Refresh = make('refresh')
export const RefreshLeft = make('refresh')
export const Right = make('check')
export const Search = make('search')
export const Setting = make('settings')
export const Star = make('star')
export const Sunny = make('sun')
export const SwitchButton = make('power')
export const Timer = make('timer')
export const TopRight = make('external')
export const TrendCharts = make('stats')
export const Unlock = make('unlock')
export const Upload = make('upload')
export const User = make('user')
export const VideoPause = make('pause')
export const VideoPlay = make('play')
export const Warning = make('warning')
export const WarningCircle = make('alert-circle')
export const WarningFilled = make('warning')
