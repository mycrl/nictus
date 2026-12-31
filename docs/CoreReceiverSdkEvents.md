# Browser Event Emitter

> `EventEmitter<T>` is an `EventTarget` base class for SDK event sources and a composition wrapper for native targets.

## Read This When

Read this page before adding or consuming receiver events, wiring DOM or WebRTC listeners, changing subscription cleanup, or replacing an event handler field.

## Responsibilities

- Use the subclass instance itself as the event target when inherited.
- Delegate to a supplied native target when composed.
- Register one or more events through one object-form `on` call.
- Accept either a callback or a per-event callback descriptor.
- Return named subscriptions together with one aggregate subscription.
- Preserve native `addEventListener` and `CustomEvent.detail` compatibility.

## Source Map

| Item                    | Path                                                                              |
| ----------------------- | --------------------------------------------------------------------------------- |
| Event methods and types | `core/receiver/src/events.ts`                                                     |
| Session events          | `core/receiver/src/session/session.ts`                                  |
| Input events            | `core/receiver/src/input/session.ts`, `core/receiver/src/input/controller.ts` |
| Renderer events         | `core/receiver/src/render/`                                                       |
| Peer and RTC events     | `core/receiver/src/rtc/`                                                      |

## Design

### Inheritance

SDK event sources extend `EventEmitter<Self>` and call `super()`:

```ts
class MediaSession extends EventEmitter<MediaSession> {
    public constructor() {
        super();
    }
}
```

When no constructor argument is supplied, `target` becomes the subclass
instance itself:

```ts
this.target = target ?? this;
```

### Composition

Native objects use `EventEmitter` as a lightweight wrapper:

```ts
const windowEvents = new EventEmitter(window);
```

The wrapper stores `window` as its target; `on` and `emit` delegate to that
object. The wrapper is not assigned onto `window`, so repeated wrappers do not
mutate native objects.

### Object-Form Registration

`on` accepts only an object. Each property name is an event name:

```ts
const listeners = input.on({
    controlchange: (enabled) => {
        console.log(enabled);
    },
    hostcursorchange: (visible) => {
        console.log(visible);
    },
});
```

There is no separate `on("event", callback)` overload. A single event uses an
object with one key:

```ts
const resize = new EventEmitter(window).on({
    resize: () => {
        console.log("resized");
    },
});
```

### Per-Event Options

An event value can be a callback descriptor instead of a callback:

```ts
const listeners = windowEvents.on({
    keydown: {
        listener: (event) => {
            console.log(event.code);
        },
        capture: true,
    },
    wheel: {
        listener: (event) => {
            console.log(event.deltaY);
        },
        capture: true,
        passive: false,
    },
    resize: {
        listener: () => {
            console.log("resized");
        },
        once: true,
    },
});
```

`once`, `capture`, and `passive` belong to that specific event descriptor. The
input controller uses `capture: true` because it must receive keyboard, mouse,
and wheel input before page-level bubble handlers consume it. `passive: false`
allows the wheel handler to call `preventDefault`.

### Aggregate and Individual Disposal

The returned object contains one `EventSubscription` per supplied event, and
the object itself is also an `EventSubscription`:

```ts
listeners.dispose();

listeners.keydown.dispose();

console.log(listeners.disposed);
```

Calling the top-level `dispose()` releases every named subscription. Calling a
named property releases only that event. The top-level `disposed` value is true
only when every named subscription is disposed.

Receiver services store the direct result of `on({...})`; no separate
subscription collector is required.

### SDK Events and Native Events

Native listeners receive the original browser event:

```ts
button.on({
    click: (event) => {
        console.log(event.button);
    },
});
```

SDK classes call `emit(name, value)`. The method dispatches a native
`CustomEvent` whose value is stored in `detail`. `on` identifies events created
by `emit` and passes that value directly to SDK listeners. Browser consumers
can still use `addEventListener`:

```ts
session.addEventListener("statechange", (event) => {
    const state = (event as CustomEvent).detail;
});
```

### Event Type Mapping

`EventMapOf<T>` derives native event names and event types from the target's
`onxxx` handler properties. TypeScript cannot directly extract the typed
generic `addEventListener` overload because conditional type resolution sees
the final string overload instead.

SDK classes that emit custom values extend `EventEmitter<Self>` and merge the
phantom `TypedEventTarget<EventMap>` marker into their declared type. The
marker exists only at compile time.

### Listener Lifetime

Each event entry creates one native listener wrapper. Its `dispose` closure
owns the local `active` flag, wrapper function, and listener options object.
Disposal marks the closure inactive and calls `removeEventListener` with the
same wrapper and options object.

No handler map, generated identifier, or per-target internal state is needed.
Repeated disposal is safe because the closure checks `active`. A `once`
descriptor uses the same disposal path before invoking its callback.

## Implementation

```text
new EventEmitter(target)
  -> target is the supplied object, or the subclass instance when omitted

emitter.on({ a, b })
  -> normalize callback or descriptor
  -> create one local wrapper and disposal closure per key
  -> register the wrapper on emitter.target
  -> return { a: subscription, b: subscription, dispose }
```

## Collaborators

| Collaborator                 | Interaction                                                    |
| ---------------------------- | -------------------------------------------------------------- |
| Browser application          | Uses object-form `on` or native `addEventListener`             |
| DOM, WebRTC, and WebGPU       | Targets wrapped by `new EventEmitter(target)`                  |
| `MediaSession` and renderers | Own event maps and forward lifecycle state                     |

## Invariants and Failure Handling

- `new EventEmitter()` without a target uses the emitter instance itself.
- `new EventEmitter(target)` delegates `on` and `emit` to the supplied target.
- `on` accepts an object and never a separate `(name, callback)` call.
- Native events pass the original event object to the callback.
- Events emitted by the SDK pass their emitted value to the callback.
- Callback parameter types come from the target event map rather than `any`.
- Each subscription closure owns one native wrapper and its removal options.
- Object-form `dispose()` releases all named listeners; each named listener can
  still be disposed independently.
- Disposal removes a registration without closing the event target.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Listener behavior in a live browser requires user validation when DOM, media, or WebRTC APIs change.

## Related Documents

- [Nictus and MediaSession](CoreReceiverSdkSession.md)
- [WebRTC session](CoreReceiverSdkRtcSession.md)
- [Media output service](CoreReceiverRenderOutput.md)
- [Browser input capture](CoreReceiverInput.md)
