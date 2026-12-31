<script lang="ts">
    // Sigil-Hvnt3r: Stingray alerts and the LTE cells the modem hears, from /api/sigil/cells.
    import Alert from '$lib/components/Alert.svelte';

    interface CellIdentity {
        mcc: number;
        mnc: number;
        mncd: number;
        tac: number;
        ci: number;
    }
    interface Cell {
        at: number;
        earfcn: number;
        pci: number;
        band: number;
        mhz: number;
        duplex: string;
        serving: boolean;
        rsrp: number | null;
        rsrq: number | null;
        rssi: number | null;
        id: CellIdentity | null;
    }
    interface SigilAlert {
        at: number;
        severity: 'Low' | 'Medium' | 'High' | 'Informational';
        message: string;
    }
    interface Snapshot {
        fw: string;
        serving: Cell | null;
        cells: Cell[];
        alerts: SigilAlert[];
        known_cells: number;
        total: number;
    }

    const OPERATORS: Record<string, string> = {
        '310-260': 'T-Mobile',
        '310-410': 'AT&T',
        '311-480': 'Verizon',
        '313-340': 'Dish',
        '311-580': 'US Cellular',
    };

    let snap = $state<Snapshot | null>(null);

    $effect(() => {
        const tick = async () => {
            if (document.hidden) return;
            try {
                const r = await fetch('/api/sigil/cells', { cache: 'no-store' });
                if (r.ok) snap = await r.json();
            } catch {
                /* the main page already reports connection errors */
            }
        };
        tick();
        const interval = setInterval(tick, 2000);
        return () => clearInterval(interval);
    });

    const plmn = (id: CellIdentity) =>
        `${String(id.mcc).padStart(3, '0')}-${String(id.mnc).padStart(id.mncd, '0')}`;
    const op = (id: CellIdentity | null) => (id ? (OPERATORS[plmn(id)] ?? plmn(id)) : '—');
    const time = (t: number) => new Date(t * 1000).toLocaleTimeString();
    const dbm = (v: number | null, unit = 'dBm') => (v == null ? '—' : `${v.toFixed(1)} ${unit}`);
    // eNB id and sector of a 28-bit E-UTRAN cell id.
    const enb = (ci: number) => `${ci >> 8}/${ci & 0xff}`;

    // One row per cell: the most recent sighting.
    const latest = $derived.by(() => {
        if (!snap) return [];
        const seen = new Set<string>();
        return snap.cells.filter((c) => {
            const k = `${c.earfcn}:${c.pci}`;
            if (seen.has(k)) return false;
            seen.add(k);
            return true;
        });
    });
    const worst = $derived(
        snap?.alerts.find((a) => a.severity === 'High') ??
            snap?.alerts.find((a) => a.severity === 'Medium') ??
            snap?.alerts[0]
    );
</script>

{#if snap}
    {#if worst}
        <Alert
            severity={worst.severity === 'Low' ? 'warning' : 'error'}
            title="Possible Stingray: {worst.severity} severity"
            titleClass="text-2xl mb-2 gap-2"
            iconClass="w-8 h-8"
        >
            <div class="flex flex-col gap-1">
                {#each snap.alerts.slice(0, 5) as a (a.at + a.message)}
                    <div>
                        <span class="font-mono text-sm">{time(a.at)}</span>
                        <b>{a.severity}</b>: {a.message}
                    </div>
                {/each}
                {#if snap.alerts.length > 5}
                    <div class="text-sm">…and {snap.alerts.length - 5} more since boot</div>
                {/if}
            </div>
        </Alert>
    {/if}
    <div class="flex flex-col gap-2 bg-white rounded-md shadow-sm p-4">
        <div class="flex flex-row justify-between items-baseline">
            <div class="text-xl">Cell towers</div>
            <div class="text-sm text-gray-500">
                {snap.known_cells} identified · {snap.total} sightings · {snap.fw}
            </div>
        </div>
        {#if snap.serving}
            {@const s = snap.serving}
            <div class="text-md">
                Camped on <b>{op(s.id)}</b> band {s.band} ({s.mhz.toFixed(1)} MHz, EARFCN {s.earfcn}),
                PCI {s.pci}{#if s.id}, TAC {s.id.tac}, eNB/sector {enb(s.id.ci)}{/if} · RSRP {dbm(
                    s.rsrp
                )} · RSRQ {dbm(s.rsrq, 'dB')}
            </div>
        {:else}
            <div class="text-md text-gray-500">No cell heard yet.</div>
        {/if}
        {#if latest.length}
            <div class="overflow-x-auto">
                <table class="table-auto text-sm w-full">
                    <thead>
                        <tr class="text-left text-gray-600">
                            <th class="pr-3">Time</th>
                            <th class="pr-3">Operator</th>
                            <th class="pr-3">Band</th>
                            <th class="pr-3">EARFCN</th>
                            <th class="pr-3">PCI</th>
                            <th class="pr-3">TAC</th>
                            <th class="pr-3">eNB/sector</th>
                            <th class="pr-3">RSRP</th>
                            <th class="pr-3">RSRQ</th>
                        </tr>
                    </thead>
                    <tbody>
                        {#each latest.slice(0, 20) as c (c.earfcn + ':' + c.pci)}
                            <tr class={c.serving ? 'font-semibold' : ''}>
                                <td class="pr-3 font-mono">{time(c.at)}</td>
                                <td class="pr-3">{op(c.id)}</td>
                                <td class="pr-3">{c.band || '?'}</td>
                                <td class="pr-3">{c.earfcn}</td>
                                <td class="pr-3">{c.pci}</td>
                                <td class="pr-3">{c.id?.tac ?? '—'}</td>
                                <td class="pr-3">{c.id ? enb(c.id.ci) : '—'}</td>
                                <td class="pr-3">{dbm(c.rsrp)}</td>
                                <td class="pr-3">{dbm(c.rsrq, 'dB')}</td>
                            </tr>
                        {/each}
                    </tbody>
                </table>
            </div>
            <div class="text-xs text-gray-500">
                Neighbour cells show no operator or ID: the modem measures them but only reads the
                identity of the cell it camps on. Every sighting is also logged on the device, in
                the sigil-cells folder next to the recordings.
            </div>
        {/if}
    </div>
{/if}
