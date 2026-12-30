<template>
  <div class="set-editor" :class="{ disabled }">
    <div v-if="candidates.length" class="candidate-list">
      <div v-for="c in candidates" :key="c.id" class="candidate-row">
        <div class="candidate-info">
          <span class="candidate-name">{{ c.name }}</span>
          <span v-if="c.hint" class="candidate-hint mono">{{ c.hint }}</span>
        </div>
        <button type="button" class="switch" :class="{ on: isSelected(c.id) }"
                role="switch" :aria-checked="isSelected(c.id)" :disabled="disabled"
                @click="toggle(c.id)">
          <span class="switch-dot"></span>
          <span>{{ isSelected(c.id) ? onLabel : offLabel }}</span>
        </button>
      </div>
    </div>
    <div v-else class="candidate-empty">{{ emptyText }}</div>

    <div v-if="extras.length" class="selected-row">
      <span class="selected-label">{{ extraLabel }}</span>
      <div class="chip-list">
        <span v-for="id in extras" :key="id" class="chip">
          {{ id }}
          <button type="button" class="chip-remove" :disabled="disabled" @click="remove(id)" title="移除">✕</button>
        </span>
      </div>
    </div>

    <div class="add-row">
      <input v-model="draft" class="glass-input add-input" :placeholder="placeholder"
             :disabled="disabled" @keydown.enter.prevent="addDraft" />
      <button type="button" class="btn btn-ghost btn-sm" :disabled="disabled || !draft.trim()" @click="addDraft">＋ 添加</button>
      <span v-if="addError" class="add-error">{{ addError }}</span>
    </div>
  </div>
</template>

<script setup>
import { computed, ref } from 'vue'

const props = defineProps({
  modelValue: { type: Array, default: () => [] },
  candidates: { type: Array, default: () => [] },
  placeholder: { type: String, default: '输入号码添加' },
  emptyText: { type: String, default: '暂无候选项，可在下方手动添加' },
  extraLabel: { type: String, default: '已选' },
  onLabel: { type: String, default: '已开启' },
  offLabel: { type: String, default: '未开启' },
  disabled: { type: Boolean, default: false },
})

const emit = defineEmits(['update:modelValue'])
const draft = ref('')
const addError = ref('')

const selected = computed(() => new Set((props.modelValue || []).map(Number)))
const candidateIds = computed(() => new Set(props.candidates.map(c => Number(c.id))))
const extras = computed(() => (props.modelValue || []).map(Number).filter(id => !candidateIds.value.has(id)))

function isSelected(id) {
  return selected.value.has(Number(id))
}

function commit(ids) {
  const unique = Array.from(new Set(ids.map(Number))).sort((a, b) => a - b)
  emit('update:modelValue', unique)
}

function toggle(id) {
  const target = Number(id)
  if (selected.value.has(target)) {
    commit((props.modelValue || []).filter(item => Number(item) !== target))
  } else {
    commit([...(props.modelValue || []), target])
  }
}

function remove(id) {
  toggle(id)
}

function addDraft() {
  addError.value = ''
  const parts = draft.value.split(/[,，\s]+/).map(s => s.trim()).filter(Boolean)
  if (!parts.length) return
  const invalid = parts.find(part => !/^\d+$/.test(part) || Number(part) <= 0)
  if (invalid) {
    addError.value = '只能填写正整数号码'
    return
  }
  commit([...(props.modelValue || []), ...parts.map(Number)])
  draft.value = ''
}
</script>

<style scoped>
.set-editor { width: 100%; display: flex; flex-direction: column; gap: 10px; }
.candidate-list { display: flex; flex-direction: column; border: 1px solid var(--border); border-radius: var(--radius-xs); overflow: hidden; max-height: 280px; overflow-y: auto; }
.candidate-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 8px 10px; border-bottom: 1px solid var(--border); }
.candidate-row:last-child { border-bottom: none; }
.candidate-info { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
.candidate-name { font-size: 13px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.candidate-hint { font-size: 11px; color: var(--text-3); flex-shrink: 0; }
.candidate-empty { padding: 10px; border: 1px dashed var(--border); border-radius: var(--radius-xs); color: var(--text-3); font-size: 12px; }
.switch { display: inline-flex; align-items: center; gap: 6px; padding: 4px 10px; border: 1px solid var(--border); border-radius: var(--radius-full); background: var(--surface); color: var(--text-2); font-size: 12px; cursor: pointer; flex-shrink: 0; transition: var(--transition); }
.switch:hover:not(:disabled) { border-color: var(--primary); }
.switch.on { background: var(--primary); border-color: var(--primary); color: white; }
.switch:disabled { opacity: 0.5; cursor: not-allowed; }
.switch-dot { width: 7px; height: 7px; border-radius: 50%; background: currentColor; opacity: 0.75; }
.selected-row { display: flex; align-items: flex-start; gap: 8px; }
.selected-label { font-size: 12px; color: var(--text-3); padding-top: 3px; flex-shrink: 0; }
.chip-list { display: flex; flex-wrap: wrap; gap: 6px; }
.chip { display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: var(--radius-full); background: var(--surface-hover); color: var(--text-2); font-size: 12px; }
.chip-remove { background: none; border: none; color: var(--text-3); cursor: pointer; padding: 0; line-height: 1; font-size: 11px; }
.chip-remove:hover:not(:disabled) { color: var(--danger); }
.add-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.add-input { max-width: 220px; }
.add-error { color: var(--danger); font-size: 12px; }
.mono { font-family: monospace; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
.btn:disabled { opacity: 0.5; cursor: not-allowed; }
</style>
