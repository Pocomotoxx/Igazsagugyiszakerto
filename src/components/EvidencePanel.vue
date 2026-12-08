<script setup>
import { ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";

const props = defineProps({ caseId: { type: Number, default: null } });
const emit = defineEmits(["error"]);

const TSA_KEY = "irbr-tsa-url";
// nem minősített, ingyenes szolgáltató; minősített (eIDAS) TSA címe ide írható
const DEFAULT_TSA = "http://timestamp.digicert.com";
function loadTsa() {
  try {
    return localStorage.getItem(TSA_KEY) || DEFAULT_TSA;
  } catch {
    return DEFAULT_TSA;
  }
}
const tsaUrl = ref(loadTsa());
const report = ref(null);
const busy = ref("");
const exportedPath = ref("");
const stamp = ref(null);
const signed = ref(null);
const signatureChecks = ref(null);

watch(
  () => props.caseId,
  () => {
    report.value = null;
    exportedPath.value = "";
    stamp.value = null;
    signed.value = null;
    signatureChecks.value = null;
  },
);

async function run(name, fn) {
  if (!props.caseId || busy.value) return;
  busy.value = name;
  const caseId = props.caseId;
  try {
    await fn(caseId);
  } catch (error) {
    emit("error", String(error));
  } finally {
    busy.value = "";
  }
}

const verify = () =>
  run("verify", async (caseId) => {
    const result = await invoke("verify_evidence", { caseId });
    if (caseId === props.caseId) report.value = result;
  });

const requestStamp = () =>
  run("stamp", async (caseId) => {
    try {
      localStorage.setItem(TSA_KEY, tsaUrl.value);
    } catch {
      // csak kényelmi beállítás
    }
    const info = await invoke("timestamp_evidence", { caseId, tsaUrl: tsaUrl.value });
    if (caseId === props.caseId) {
      stamp.value = info;
      report.value = await invoke("verify_evidence", { caseId });
    }
  });

const signWithCard = () =>
  run("sign", async (caseId) => {
    const result = await invoke("sign_evidence_with_card", { caseId });
    if (caseId === props.caseId) {
      signed.value = result;
      report.value = await invoke("verify_evidence", { caseId });
    }
  });

const checkSignatures = () =>
  run("checksig", async (caseId) => {
    const result = await invoke("verify_card_signatures", { caseId });
    if (caseId === props.caseId) signatureChecks.value = result;
  });

const exportLog = () =>
  run("export", async (caseId) => {
    const path = await invoke("export_evidence", { caseId });
    if (caseId === props.caseId) exportedPath.value = path;
  });
</script>

<template>
  <div class="mb-5 rounded-2xl border border-slate-200 bg-white/70 p-4 text-sm">
    <div class="flex flex-wrap items-center gap-2">
      <div class="font-semibold text-slate-900">Bizonyíték-napló</div>
      <span class="text-xs text-slate-500">Minden rögzítés aláírt, láncolt bejegyzés; a lánc fejére külső időbélyeg kérhető.</span>
      <div class="ml-auto flex flex-wrap items-center gap-2">
        <button class="rounded-full border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold hover:border-slate-300 disabled:opacity-50" :disabled="!caseId || !!busy" @click="verify">
          {{ busy === "verify" ? "Ellenőrzés…" : "Lánc ellenőrzése" }}
        </button>
        <button class="rounded-full border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold hover:border-slate-300 disabled:opacity-50" :disabled="!caseId || !!busy" @click="checkSignatures">
          {{ busy === "checksig" ? "Ellenőrzés…" : "Aláírások ellenőrzése" }}
        </button>
        <button class="rounded-full border border-slate-200 bg-white px-3 py-1.5 text-xs font-semibold hover:border-slate-300 disabled:opacity-50" :disabled="!caseId || !!busy" @click="exportLog">
          {{ busy === "export" ? "Exportálás…" : "Exportálás (JSON + .tsr)" }}
        </button>
      </div>
    </div>

    <div class="mt-3 flex flex-wrap items-center gap-2">
      <label class="text-xs font-semibold text-slate-600" for="tsa">Időbélyeg-szolgáltató (TSA, http://)</label>
      <input id="tsa" v-model="tsaUrl" class="min-w-[240px] flex-1 rounded-xl border border-slate-200 bg-white px-3 py-1.5 text-xs outline-none focus:border-slate-400" />
      <button class="rounded-full bg-slate-900 px-3 py-1.5 text-xs font-semibold text-white hover:bg-slate-700 disabled:opacity-50" :disabled="!caseId || !!busy" @click="requestStamp">
        {{ busy === "stamp" ? "Kérés…" : "Időbélyeg kérése" }}
      </button>
    </div>

    <div class="mt-3 flex flex-wrap items-center gap-2">
      <button class="rounded-full bg-violet-700 px-3 py-1.5 text-xs font-semibold text-white hover:bg-violet-600 disabled:opacity-50" :disabled="!caseId || !!busy" @click="signWithCard">
        {{ busy === "sign" ? "Aláírás…" : "Aláírás kártyával" }}
      </button>
      <span class="text-xs text-slate-500">Tedd be a kártyát (vagy csatlakoztasd a tokent); a tanúsítványt és a PIN-t a Windows kéri be.</span>
    </div>

    <div v-if="signed" class="mt-2 rounded-xl bg-violet-50 px-3 py-2 text-xs text-violet-900">
      A napló aláírva a(z) {{ signed.head_seq }}. bejegyzésig. Aláíró: {{ signed.signer.subject }} (kibocsátó: {{ signed.signer.issuer }}).
      <div class="break-all text-slate-600">Fájlok: {{ signed.json_path }} és {{ signed.signature_path }}</div>
    </div>

    <ul v-if="signatureChecks" class="mt-2 grid gap-1 text-xs">
      <li v-if="signatureChecks.length === 0" class="text-slate-600">Ebben az ügyben még nincs kártyás aláírás.</li>
      <li v-for="check in signatureChecks" :key="check.seq" :class="check.ok ? 'text-emerald-700' : 'text-rose-700'">
        {{ check.seq }}. bejegyzés · {{ check.signed_at }} · {{ check.message }}
      </li>
    </ul>

    <div v-if="stamp" class="mt-2 rounded-xl bg-emerald-50 px-3 py-2 text-xs text-emerald-900">
      Időbélyeg rögzítve a(z) {{ stamp.head_seq }}. bejegyzésig. A szolgáltató ideje: {{ stamp.gen_time }}.
    </div>

    <div v-if="report" class="mt-3 grid gap-1 text-xs">
      <div :class="report.ok ? 'text-emerald-700' : 'text-rose-700'" class="font-semibold">
        {{ report.ok ? "A lánc ép: nincs eltérés." : "Eltérést találtam!" }}
        <span class="font-normal text-slate-600">
          Bejegyzések: {{ report.entries }}, időbélyeg nélküli: {{ report.untimestamped }}, időbélyegek: {{ report.timestamps.length }}.
        </span>
      </div>
      <ul v-if="report.problems.length" class="list-disc pl-5 text-rose-700">
        <li v-for="problem in report.problems" :key="problem">{{ problem }}</li>
      </ul>
      <div class="break-all text-slate-500">Lánc feje (SHA-256): {{ report.head_hash }}</div>
    </div>

    <div v-if="exportedPath" class="mt-2 text-xs text-slate-600">
      Exportálva: {{ exportedPath }}
      <button class="ml-2 underline" @click="revealItemInDir(exportedPath)">Mappa megnyitása</button>
    </div>

    <p class="mt-3 text-[11px] leading-relaxed text-slate-500">
      A helyi aláírókulcs a naplót védi a módosítás ellen, de a szakértő személyét nem igazolja; a személyt a kártyás aláírás
      köti a naplóhoz. Az aláírás tanúsítványának megbízhatóságát (lánc, visszavonás) az alkalmazás nem vizsgálja. Az időbélyeg
      szolgáltatója nem feltétlenül minősített; az .tsr fájl aláírását az exportált JSON-ban leírt módon (OpenSSL) külön kell ellenőrizni.
      Javasolt sorrend: rögzítések, Aláírás kártyával, majd Időbélyeg kérése (így az időbélyeg az aláírás bejegyzését is lefedi).
    </p>
  </div>
</template>
