const emittedEvents = new WeakSet<Event>();
declare const eventMapType: unique symbol;

type EventFromHandler<Handler> =
    NonNullable<Handler> extends (event: infer Event) => unknown ? Event : never;

/**
 * Native EventTargets expose the same event type on `onxxx` properties and the
 * typed `addEventListener` overload. TypeScript resolves a conditional type
 * against the final string overload of `addEventListener`, so the handler
 * property is the reliable source for the target's event map.
 */
type HandlerEventMap<T> = {
    [Key in keyof T as Key extends `on${infer EventName}` ? EventName : never]: EventFromHandler<
        T[Key]
    >;
};

type EventMapOf<T extends EventTarget> =
    T extends TypedEventTarget<infer EventMap> ? EventMap : HandlerEventMap<T>;

/**
 * Phantom event-map marker for SDK classes whose events are not represented by
 * native `onxxx` properties.
 */
export interface TypedEventTarget<EventMap extends object> {
    readonly [eventMapType]?: EventMap;
}

/**
 * Idempotent handle returned by an event registration.
 */
export interface EventSubscription {
    /**
     * Whether this listener has been removed from its target.
     */
    readonly disposed: boolean;

    /**
     * Removes the listener from its target.
     */
    dispose(): void;
}

interface EventListenerRegistration<Value> {
    listener: (value: Value) => void;
    once?: boolean;
    capture?: boolean;
    passive?: boolean;
}

/**
 * Base class for SDK event sources, and wrapper for an existing `EventTarget`.
 *
 * Subclasses call `super()` and use themselves as the event target:
 *
 * ```ts
 * class Service extends EventEmitter<Service> {
 *     public constructor() {
 *         super();
 *     }
 * }
 * ```
 *
 * Native targets use composition:
 *
 * ```ts
 * const events = new EventEmitter(window);
 * const listeners = events.on({
 *     resize: () => {
 *         console.log("resized");
 *     },
 * });
 * ```
 */
export class EventEmitter<T extends EventTarget = EventTarget> extends EventTarget {
    private readonly target: EventTarget;

    public constructor(target?: T) {
        super();
        this.target = target ?? this;
    }

    /**
     * Subscribes to one or more events through one object.
     *
     * The returned object contains one subscription per supplied event and is
     * itself a subscription. Its `dispose()` removes every child, while each
     * named property can be disposed independently.
     */
    public on<EventNames extends keyof EventMapOf<T> & string>(
        listeners: {
            [EventName in EventNames]:
                | ((value: EventMapOf<T>[EventName]) => void)
                | EventListenerRegistration<EventMapOf<T>[EventName]>;
        },
    ): {
        [EventName in EventNames]: EventSubscription;
    } & EventSubscription {
        const target = this.target;
        const subscriptions: Record<string, EventSubscription> = {};

        for (const [type, registration] of Object.entries(listeners)) {
            if (!registration) {
                continue;
            }

            const descriptor: EventListenerRegistration<unknown> =
                typeof registration === "function"
                    ? {
                          listener: registration as (value: unknown) => void,
                      }
                    : (registration as EventListenerRegistration<unknown>);
            const listenerOptions: AddEventListenerOptions = {
                capture: descriptor.capture,
                passive: descriptor.passive,
            };
            let active = true;
            let handler: EventListener;
            const dispose = (): void => {
                if (!active) {
                    return;
                }

                active = false;
                target.removeEventListener(type, handler, listenerOptions);
            };

            handler = (event) => {
                if (descriptor.once) {
                    dispose();
                }

                const value = emittedEvents.has(event)
                    ? (event as CustomEvent<unknown>).detail
                    : event;
                descriptor.listener(value);
            };

            target.addEventListener(type, handler, listenerOptions);
            subscriptions[type] = {
                get disposed() {
                    return !active;
                },
                dispose,
            };
        }

        Object.defineProperties(subscriptions, {
            disposed: {
                get: () => Object.values(subscriptions).every((item) => item.disposed),
            },
            dispose: {
                value: () => {
                    for (const subscription of Object.values(subscriptions)) {
                        subscription.dispose();
                    }
                },
            },
        });

        return subscriptions as {
            [EventName in EventNames]: EventSubscription;
        } & EventSubscription;
    }

    /**
     * Dispatches one SDK value through the underlying event target.
     */
    public emit<EventName extends keyof EventMapOf<T> & string>(
        name: EventName,
        ...args: undefined extends EventMapOf<T>[EventName]
            ? [value?: EventMapOf<T>[EventName]]
            : [value: EventMapOf<T>[EventName]]
    ): boolean {
        const event = new CustomEvent(name, {
            detail: args[0],
        });
        emittedEvents.add(event);

        return this.target.dispatchEvent(event);
    }
}
