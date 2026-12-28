/**
 * Undo and redo for frame adjustments (C/M/Y/D and Look & Tone, curves and rotation included).
 *
 * A step is everything one gesture changed: a whole slider drag, a held key, or a button that edits many frames.
 * It remembers only the frames it touched, as they were before.
 */
const MAX_STEPS = 100;

const settingsOf = (f) => ({ frame: f.frame, state: f.state, adjust: f.adjust, frontier: f.frontier });

export class UndoStack {
  constructor() {
    this.steps = [];
    this.undone = [];
    this.gesture = 0;
  }

  /** Call when a new press, key or scroll starts; edits until the next one belong to the same step. */
  newGesture() {
    this.gesture += 1;
  }

  /** Remember `frames` as they are now, just before they change. `context` comes back with the step. */
  note(frames, context) {
    this.undone = []; // a new edit replaces what was undone
    let step = this.steps.at(-1);
    if (step?.gesture !== this.gesture) {
      step = { gesture: this.gesture, context, before: new Map() };
      this.steps.push(step);
      if (this.steps.length > MAX_STEPS) this.steps.shift();
    }
    for (const f of frames) {
      if (!step.before.has(f.frame)) step.before.set(f.frame, settingsOf(f));
    }
  }

  /**
   * The newest step that still changes something in `editable` frames, as `{ context, changed }`; null if there is none.
   * `keyOf` turns a frame's settings into a string to compare them by. `now` is the part of the context that may have
   * changed since; it is kept with the frames as they are now, so the step can be taken back the other way.
   */
  undo(editable, keyOf, now) {
    return this.move(this.steps, this.undone, editable, keyOf, now);
  }

  /** The last undone step, in the same form. */
  redo(editable, keyOf, now) {
    return this.move(this.undone, this.steps, editable, keyOf, now);
  }

  move(from, to, editable, keyOf, now) {
    while (from.length > 0) {
      const { context, before } = from.pop();
      const frames = editable.filter((f) => before.has(f.frame) && keyOf(f) !== keyOf(before.get(f.frame)));
      if (frames.length === 0) continue;
      to.push({ context: { ...context, ...now }, before: new Map(frames.map((f) => [f.frame, settingsOf(f)])) });
      return { context, changed: frames.map((f) => before.get(f.frame)) };
    }
    return null;
  }

  clear() {
    this.steps = [];
    this.undone = [];
  }
}
