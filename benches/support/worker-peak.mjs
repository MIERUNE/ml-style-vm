import {strict as assert} from 'node:assert';

// Count distinct source geometries held by the direct builders. A row can
// be in both the tile cache and the pending list for a dashed family.
export class GeometryPeak {
    rows = 0;
    points = 0;
    pendingRows = 0;
    pendingPoints = 0;
    releaseRows = 0;
    releasePoints = 0;
    visits = 0;
    peakVisit = 0;
    loadedPoints = 0;
    // Only the unbounded stream retains every non-final row.
    streamPeak = 0;
    peak = {rows: 0, points: 0, pendingRows: 0, pendingPoints: 0, heapUsed: 0};

    constructor(snapshot, sampleVisit) {
        this.snapshot = snapshot;
        this.sampleVisit = sampleVisit;
        this.base = snapshot();
    }

    sample() {
        this.peak.heapUsed = Math.max(this.peak.heapUsed, this.snapshot() - this.base);
    }

    load(geometry, fresh, final, pending) {
        const points = geometry.reduce((sum, part) => sum + part.length, 0);
        if (fresh) {
            this.rows++;
            this.points += points;
            this.loadedPoints += points;
        }
        this.peak.rows = Math.max(this.peak.rows, this.rows);
        this.visits++;
        if (this.points > this.peak.points) {
            this.peak.points = this.points;
            this.peakVisit = this.visits;
        }
        if (pending) {
            this.pendingRows++;
            this.pendingPoints += points;
        }
        if (this.visits % 128 === 0 || this.visits === this.sampleVisit) this.sample();
        if (!final) {
            this.streamPeak = Math.max(this.streamPeak, this.points);
            return;
        }
        if (pending) {
            // Retain the projected points through dependency resolution and tessellation.
            this.releaseRows++;
            this.releasePoints += points;
        } else {
            this.release(points);
        }
    }

    release(points) {
        this.rows--;
        this.points -= points;
    }

    endBucket() {
        this.peak.pendingRows = Math.max(this.peak.pendingRows, this.pendingRows);
        this.peak.pendingPoints = Math.max(this.peak.pendingPoints, this.pendingPoints);
        this.rows -= this.releaseRows;
        this.points -= this.releasePoints;
        this.pendingRows = this.pendingPoints = this.releaseRows = this.releasePoints = 0;
        this.sample();
    }

    finish(lastUse) {
        if (lastUse) {
            assert.equal(this.rows, 0);
            assert.equal(this.points, 0);
        }
        return this.peak;
    }
}
