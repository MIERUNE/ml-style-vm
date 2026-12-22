import {strict as assert} from 'node:assert';

// One budget per tile. Each layer has its own row slots, even if MVT IDs
// or row numbers coincide. Only rows with another use can enter the cache.
export class PointCache {
    points = 0;
    rows = 0;
    peakPoints = 0;
    peakRows = 0;

    constructor(limit, longest, peak) {
        assert(Number.isSafeInteger(limit) && limit >= 0, 'Expected a nonnegative point budget');
        this.limit = limit;
        this.ranked = longest ? [] : null;
        this.peak = peak;
    }

    layer(length, read) {
        const slots = new Array(length);
        const lookup = (index, final) => {
            const entry = slots[index];
            if (!entry) return read(index);
            if (final) {
                if (this.ranked) this.ranked.splice(this.ranked.indexOf(entry), 1);
                this.remove(entry);
            }
            return entry.feature;
        };
        // The point count is known only after GL JS has projected the row.
        lookup.retain = (index, feature) => {
            const points = feature.geometry.reduce((n, part) => n + part.length, 0);
            if (!points || points > this.limit || !this.makeRoom(points)) {
                this.peak?.release(points);
                return;
            }
            const entry = {slots, index, feature, points};
            if (this.ranked) {
                // Descending size, oldest first for equal costs.
                let lo = 0, hi = this.ranked.length;
                while (lo < hi) {
                    const mid = (lo + hi) >>> 1;
                    if (this.ranked[mid].points >= points) lo = mid + 1;
                    else hi = mid;
                }
                this.ranked.splice(lo, 0, entry);
            }
            slots[index] = entry;
            this.points += points;
            this.peakPoints = Math.max(this.peakPoints, this.points);
            this.peakRows = Math.max(this.peakRows, ++this.rows);
        };
        return lookup;
    }

    makeRoom(points) {
        let need = this.points + points - this.limit;
        if (need <= 0) return true;
        if (!this.ranked) return false;
        // Check that strictly shorter rows can cover the entire deficit
        // before evicting anything. A rejected row leaves all hits intact.
        let keep = this.ranked.length;
        while (need > 0) {
            const victim = this.ranked[--keep];
            if (victim.points >= points) return false;
            need -= victim.points;
        }
        while (this.ranked.length > keep) {
            const victim = this.ranked.pop();
            this.remove(victim);
            this.peak?.release(victim.points);
        }
        return true;
    }

    remove(entry) {
        entry.slots[entry.index] = undefined;
        this.points -= entry.points;
        this.rows--;
    }
}

// Untimed oracle. Derive final uses from GL JS draw order, independent
// of the guest flags. Rebuild the victim order from a Map on each miss.
export function replayCache(visits, mode, limit) {
    const last = new Map(visits.map((row, i) => [row, i]));
    const resident = new Map();
    let points = 0, peakCachedPoints = 0, peakPoints = 0, loads = 0, pointLoads = 0;
    for (const [i, row] of visits.entries()) {
        if (resident.has(row)) {
            if (i === last.get(row)) {
                points -= resident.get(row);
                resident.delete(row);
            }
            continue;
        }
        const size = row.loadGeometry().reduce((n, part) => n + part.length, 0);
        loads++;
        pointLoads += size;
        peakPoints = Math.max(peakPoints, points + size);
        // The unbounded stream retains even an empty row until its last use.
        if (i === last.get(row) || (mode !== 'stream' && (!size || size > limit))) continue;
        if (mode !== 'stream' && points + size > limit) {
            if (mode !== 'longest') continue;
            const victims = [...resident].reverse().filter(([, n]) => n < size).sort((a, b) => a[1] - b[1]);
            if (points + size - victims.reduce((sum, [, n]) => sum + n, 0) > limit) continue;
            for (const [victim, n] of victims) {
                resident.delete(victim);
                points -= n;
                if (points + size <= limit) break;
            }
        }
        resident.set(row, size);
        points += size;
        peakCachedPoints = Math.max(peakCachedPoints, points);
    }
    return {loads, pointLoads, peakCachedPoints, peakPoints};
}
