# Coding Practices Guide

## Purpose

This document defines general coding practices that should be followed
when creating, modifying, or reviewing code.

The goal is to produce code that is:

-   Readable
-   Maintainable
-   Testable
-   Secure
-   Reliable
-   Understandable
-   Appropriately performant
-   Simple without being simplistic

These guidelines are intended to be applied across languages,
frameworks, and services unless a project-specific convention or
technical constraint requires otherwise.

> **Important:** Guidelines and numeric thresholds are heuristics, not
> goals to satisfy mechanically. Do not split files, introduce
> abstractions, or otherwise change a design solely to satisfy a metric
> if doing so makes the code less cohesive, readable, maintainable, or
> correct.

------------------------------------------------------------------------

# 1. General Principles

## 1.1 Prefer simple solutions

**DO:**

-   Prefer the simplest design that correctly satisfies the
    requirements.
-   Solve the current problem before designing for hypothetical future
    requirements.
-   Prefer straightforward control flow and explicit behavior.
-   Reuse existing project patterns when they are appropriate.
-   Introduce complexity only when it provides a clear benefit.

**DO NOT:**

-   Over-engineer simple functionality.
-   Add unnecessary layers, wrappers, factories, managers, or
    abstractions.
-   Introduce a design pattern merely because it is available.
-   Optimize for theoretical scalability when there is no demonstrated
    requirement.
-   Rewrite working code without a clear reason.

------------------------------------------------------------------------

## 1.2 Follow the existing codebase

Before adding new functionality:

1.  Inspect the surrounding code.
2.  Search for existing implementations of similar functionality.
3.  Identify established naming, error-handling, testing, and
    architectural patterns.
4.  Reuse existing utilities and abstractions when appropriate.
5.  Follow existing conventions unless there is a documented reason to
    change them.

**DO NOT:**

-   Create a second implementation of functionality that already exists.
-   Introduce a new pattern when the codebase already has an established
    equivalent without good reason.
-   Mix multiple approaches to the same problem unnecessarily.

------------------------------------------------------------------------

# 2. SOLID Principles

SOLID principles should guide design, but should not be applied
mechanically.

## 2.1 Single Responsibility Principle

A module, class, or function should have a focused responsibility.

**DO:**

-   Separate unrelated responsibilities.
-   Keep business logic separate from infrastructure, persistence,
    presentation, and transport concerns when appropriate.
-   Extract functionality when a component becomes difficult to
    understand or change.

**DO NOT:**

-   Create "God classes" or "God functions".
-   Put database access, business logic, formatting, networking, and
    unrelated operations into one component.
-   Split code into artificial micro-components solely to satisfy a
    line-count rule.

------------------------------------------------------------------------

## 2.2 Open/Closed Principle

Code should be designed so that new behavior can be added without
repeatedly modifying stable logic when extension is genuinely expected.

**DO:**

-   Use composition, interfaces, configuration, or polymorphism where
    they naturally fit.
-   Isolate variation points that are expected to change.

**DO NOT:**

-   Build elaborate plugin systems for behavior that has no realistic
    variation.
-   Replace a simple conditional with unnecessary abstraction merely to
    demonstrate OCP.

------------------------------------------------------------------------

## 2.3 Liskov Substitution Principle

Implementations of an abstraction should honor the contract expected by
consumers.

**DO:**

-   Keep implementations compatible with the behavior promised by their
    interfaces or base types.
-   Preserve expected error and return-value semantics.

**DO NOT:**

-   Create subclasses or implementations that violate the assumptions of
    the abstraction.
-   Use inheritance simply for code reuse when the relationship is not
    conceptually valid.

------------------------------------------------------------------------

## 2.4 Interface Segregation Principle

Consumers should not be forced to depend on functionality they do not
need.

**DO:**

-   Prefer focused interfaces.
-   Define interfaces around actual consumer requirements.

**DO NOT:**

-   Create huge interfaces containing unrelated operations.
-   Force every implementation to support irrelevant methods.

------------------------------------------------------------------------

## 2.5 Dependency Inversion Principle

High-level business logic should not be tightly coupled to replaceable
low-level implementation details.

**DO:**

-   Keep domain/business logic independent from infrastructure where
    practical.
-   Inject dependencies when it improves testability or decoupling.
-   Depend on stable abstractions when there is a real need for
    substitution.

**DO NOT:**

-   Introduce interfaces for every class without a reason.
-   Build dependency-injection layers that add complexity without
    providing meaningful flexibility or testability.

------------------------------------------------------------------------

# 3. File and Function Size

Size limits should be treated as indicators of potential design
problems.

## 3.1 Files

**PREFER:**

-   Keeping source files below approximately **250 lines of code
    (LOC)**.
-   Splitting a file when it contains multiple unrelated
    responsibilities or clearly separable cohesive units.

**WHEN A FILE EXCEEDS 250 LOC:**

-   Check whether it contains multiple responsibilities.
-   Check whether large sections can be extracted into cohesive modules.
-   Check whether repeated logic can be consolidated.
-   Do not split the file simply to meet the numerical threshold.

**DO NOT:**

-   Create dozens of tiny files containing one trivial function each
    solely to meet a LOC limit.
-   Split tightly coupled code into arbitrary fragments that make the
    system harder to understand.

------------------------------------------------------------------------

## 3.2 Functions and methods

**PREFER:**

-   Keeping functions below approximately **50 lines of code**.
-   Keeping functions focused on one logical operation.
-   Using early returns to reduce unnecessary nesting.

**DO NOT:**

-   Create very large functions containing unrelated operations.
-   Use excessive nesting to implement complex logic.
-   Extract trivial one-line functions solely to reduce line count.

------------------------------------------------------------------------

## 3.3 Parameters

**PREFER:**

-   A small number of meaningful parameters.
-   Grouping genuinely related parameters into a cohesive type or object
    when appropriate.

**DO NOT:**

-   Create functions with excessive parameter lists.
-   Introduce parameter objects merely to hide a poorly designed API.

------------------------------------------------------------------------

# 4. Cohesion and Coupling

## 4.1 High cohesion

Related functionality should live together.

**DO:**

-   Keep modules focused around a feature, domain concept, or clear
    responsibility.
-   Place behavior near the data or domain it primarily operates on when
    appropriate.

**DO NOT:**

-   Create generic dumping-ground modules such as `misc.ts`,
    `random.ts`, or `everything.ts`.
-   Put unrelated functionality into a shared utility file.

------------------------------------------------------------------------

## 4.2 Low coupling

Modules should depend on as little unrelated implementation detail as
practical.

**DO:**

-   Keep dependencies explicit.
-   Depend on stable interfaces or boundaries where substitution is
    genuinely required.
-   Minimize knowledge of internal implementation details.

**DO NOT:**

-   Create unnecessary cross-module dependencies.
-   Reach deeply into another module's internal state.
-   Create circular dependencies.

------------------------------------------------------------------------

## 4.3 Dependency direction

Dependencies should generally flow in a predictable direction.

**DO:**

-   Keep lower-level utilities independent of higher-level application
    modules where possible.
-   Keep domain/business logic independent from presentation concerns.

**DO NOT:**

-   Create circular dependency chains.
-   Make foundational modules depend on application-specific modules.

------------------------------------------------------------------------

# 5. Avoid Duplication

## 5.1 Reuse existing functionality

**DO:**

-   Search the codebase before implementing functionality that may
    already exist.
-   Reuse shared validation, formatting, API, database, logging, and
    error-handling utilities when appropriate.
-   Consolidate genuinely duplicated business logic.

**DO NOT:**

-   Copy and modify the same logic across multiple files.
-   Create slightly different versions of the same utility without a
    clear reason.

------------------------------------------------------------------------

## 5.2 Do not over-abstract duplication

Not all duplication should immediately become an abstraction.

**DO:**

-   Consider whether duplicated code represents a stable shared concept.
-   Extract shared functionality when duplication creates maintenance
    risk.

**DO NOT:**

-   Create an abstraction for two pieces of code merely because they
    look similar.
-   Force unrelated concepts into one generic helper.

Prefer **duplication over a bad abstraction** when the relationship
between the duplicated code is uncertain.

------------------------------------------------------------------------

# 6. Naming

Names should communicate intent.

**DO:**

-   Use descriptive names.
-   Use domain terminology consistently.
-   Name functions after what they do.
-   Name boolean values as predicates when appropriate, such as
    `isActive`, `hasPermission`, or `canEdit`.
-   Use consistent naming conventions within the language and project.

**DO NOT:**

-   Use meaningless names such as `x`, `data2`, `temp`, or `thing` when
    a meaningful name is possible.
-   Use misleading names.
-   Use unexplained abbreviations.
-   Use the same name for different concepts.

------------------------------------------------------------------------

# 7. Abstraction and Design Patterns

## 7.1 Use abstractions deliberately

**DO:**

-   Introduce abstractions when they reduce coupling, improve
    testability, isolate variation, or represent a meaningful domain
    concept.
-   Keep abstractions small and understandable.

**DO NOT:**

-   Create an interface for every class.
-   Create factories for objects that can be constructed directly.
-   Create repositories, services, managers, adapters, or providers
    without a concrete reason.
-   Introduce design patterns merely to demonstrate knowledge of them.

------------------------------------------------------------------------

## 7.2 Prefer composition where appropriate

Prefer composition when behavior can be assembled from smaller
components without requiring an artificial inheritance hierarchy.

**DO NOT:**

-   Use inheritance solely to share implementation.
-   Create deep inheritance trees.
-   Use inheritance when the relationship is not genuinely "is-a".

------------------------------------------------------------------------

# 8. Control Flow and Complexity

**DO:**

-   Keep control flow straightforward.
-   Use guard clauses and early returns where they improve readability.
-   Extract complex business rules into named functions.
-   Simplify complicated boolean expressions.
-   Keep branching logic close to the domain it represents.

**DO NOT:**

-   Create deeply nested conditionals.
-   Create functions with excessive branching.
-   Use giant `switch` or `if/else` structures when a more maintainable
    design is clearly appropriate.
-   Hide complex logic inside clever one-liners.
-   Use recursion when a simpler iterative approach is clearer and
    safer.

Complexity should be reduced when it materially affects readability,
testing, or maintainability.

------------------------------------------------------------------------

# 9. Type Safety and Validation

**DO:**

-   Use the strongest practical type system available.
-   Define meaningful types for domain concepts.
-   Validate data received from external or untrusted boundaries.
-   Validate assumptions at API, file, database, message, and user-input
    boundaries as appropriate.
-   Keep compile-time and runtime validation responsibilities clear.

**DO NOT:**

-   Use `any` or equivalent escape hatches merely to silence type
    errors.
-   Cast values blindly.
-   Assume external data has the expected shape.
-   Duplicate type definitions unnecessarily.

If an unsafe type escape is genuinely unavoidable, isolate it at the
boundary and document why.

------------------------------------------------------------------------

# 10. Error Handling

**DO:**

-   Handle errors explicitly.
-   Distinguish expected/recoverable failures from unexpected failures.
-   Preserve useful error context.
-   Return actionable errors to callers where appropriate.
-   Retry only operations that are safe to retry.
-   Use exponential backoff for transient failures where appropriate.
-   Log failures with enough context to diagnose them.

**DO NOT:**

-   Silently swallow exceptions.
-   Use empty `catch` blocks unless the ignored error is intentional and
    documented.
-   Return generic errors when a meaningful error can safely be
    provided.
-   Expose internal implementation details, stack traces, secrets, or
    sensitive data to end users.
-   Retry non-idempotent operations blindly.
-   Use exceptions as normal control flow when the language provides a
    clearer mechanism.

------------------------------------------------------------------------

# 11. Security

Security practices are mandatory regardless of convenience.

## 11.1 Input

**DO:**

-   Validate and sanitize untrusted input.
-   Perform security validation on the server side.
-   Use parameterized database queries.
-   Enforce authorization on the server.

**DO NOT:**

-   Trust client-provided authorization or identity information.
-   Rely solely on client-side validation.
-   Construct SQL queries through string concatenation.
-   Render untrusted content without appropriate escaping or
    sanitization.

------------------------------------------------------------------------

## 11.2 Secrets

**DO:**

-   Use environment variables or an appropriate secret-management
    system.
-   Keep credentials out of source control.

**DO NOT:**

-   Hard-code passwords, API keys, tokens, private keys, or other
    secrets.
-   Commit `.env` files containing real credentials.
-   Place secrets in URLs, logs, or error messages.

------------------------------------------------------------------------

## 11.3 Sensitive information

**DO:**

-   Minimize collection and exposure of sensitive information.
-   Redact sensitive values from logs.
-   Apply least-privilege access.

**DO NOT:**

-   Log passwords, authentication tokens, private keys, or unnecessary
    PII.
-   Return sensitive fields unnecessarily from APIs.
-   Give components or services more access than they require.

------------------------------------------------------------------------

# 12. Database Practices

**DO:**

-   Use parameterized queries or safe query builders.
-   Use transactions when multiple operations must be atomic.
-   Add appropriate indexes based on actual query patterns.
-   Paginate large result sets.
-   Select only the fields required where practical.
-   Use connection pooling appropriately.
-   Check query performance when working with large datasets.
-   Scope queries correctly to the relevant tenant/user when
    multi-tenancy exists.

**DO NOT:**

-   Build SQL using string concatenation with user-controlled values.
-   Fetch unbounded datasets unnecessarily.
-   Introduce N+1 queries.
-   Perform expensive database work repeatedly inside loops when
    batching is possible.
-   Keep database connections open unnecessarily.
-   Assume an index is useful without considering the query pattern.

------------------------------------------------------------------------

# 13. API and External Communication

**DO:**

-   Define clear request and response contracts.
-   Validate requests and responses at appropriate boundaries.
-   Return consistent error structures.
-   Make operations idempotent where appropriate.
-   Set reasonable timeouts for external calls.
-   Handle transient failures explicitly.
-   Keep external dependencies isolated from core business logic where
    practical.

**DO NOT:**

-   Assume external services are always available.
-   Make unbounded network calls without timeouts.
-   Retry every failure indiscriminately.
-   Leak internal database or implementation details through API
    responses.
-   Duplicate API-client logic throughout the codebase.

------------------------------------------------------------------------

# 14. State Management

**DO:**

-   Keep state as close as practical to the component/module that owns
    it.
-   Use shared state only when multiple consumers genuinely need it.
-   Keep server state separate from local UI state when the architecture
    supports this distinction.
-   Make state transitions predictable.

**DO NOT:**

-   Put all application data into global state by default.
-   Duplicate the same source of truth across multiple stores.
-   Mutate shared state unpredictably.
-   Store sensitive information in insecure client-side storage.

------------------------------------------------------------------------

# 15. Performance

## 15.1 General rule

**Measure before optimizing.**

**DO:**

-   Identify actual bottlenecks.
-   Optimize based on evidence.
-   Consider algorithmic complexity.
-   Cache expensive operations when appropriate.
-   Batch repeated operations.
-   Use pagination for large collections.
-   Lazy-load expensive resources when appropriate.

**DO NOT:**

-   Add caching everywhere without understanding invalidation.
-   Add memoization without evidence that it helps.
-   Optimize trivial code at the expense of readability.
-   Introduce concurrency solely because it appears faster.
-   Trade correctness or maintainability for speculative performance.

------------------------------------------------------------------------

## 15.2 Frontend performance

Where applicable:

-   Avoid unnecessary renders.
-   Lazy-load large features.
-   Avoid loading large resources unnecessarily.
-   Virtualize very large lists.
-   Debounce/throttle high-frequency user input where appropriate.

------------------------------------------------------------------------

## 15.3 Backend performance

Where applicable:

-   Avoid blocking operations in latency-sensitive request paths.
-   Batch repeated database or network operations.
-   Use appropriate connection pooling.
-   Move expensive work to background processing when appropriate.

------------------------------------------------------------------------

# 16. Logging and Observability

**DO:**

-   Use meaningful log levels.
-   Include request/correlation IDs where applicable.
-   Include enough context to diagnose failures.
-   Prefer structured logging in services that support it.
-   Record important operational events.

**DO NOT:**

-   Log passwords, tokens, private keys, or unnecessary PII.
-   Log the same error repeatedly at multiple layers without adding
    context.
-   Use logging as a substitute for proper error handling.
-   Fill logs with noisy messages that provide no diagnostic value.

------------------------------------------------------------------------

# 17. Comments and Documentation

**DO:**

-   Explain **why** non-obvious code exists.
-   Document important assumptions and edge cases.
-   Document public APIs and complex behavior.
-   Explain intentional workarounds.
-   Keep documentation close to the code it describes.

**DO NOT:**

-   Write comments that simply restate obvious code.
-   Leave stale comments.
-   Leave commented-out old code.
-   Use comments to compensate for unnecessarily confusing code.

Prefer improving the code itself before adding a comment to explain
avoidable complexity.

------------------------------------------------------------------------

# 18. Testing

**DO:**

-   Test behavior and outcomes rather than implementation details.
-   Test important success and failure paths.
-   Unit-test business logic.
-   Integration-test important boundaries.
-   Use end-to-end tests for critical user workflows where appropriate.
-   Include regression tests when fixing bugs.
-   Keep tests deterministic and isolated.

**DO NOT:**

-   Skip tests for important business logic.
-   Write tests that depend unnecessarily on external services.
-   Make tests dependent on execution order.
-   Test private implementation details when public behavior can be
    tested instead.
-   Add tests solely to increase coverage without testing meaningful
    behavior.

------------------------------------------------------------------------

# 19. Maintainability

**DO:**

-   Keep modules focused.
-   Keep public interfaces small.
-   Remove dead code.
-   Remove obsolete dependencies.
-   Keep configuration explicit.
-   Refactor when complexity becomes a recurring source of defects.

**DO NOT:**

-   Keep unused code "just in case".
-   Keep commented-out historical implementations.
-   Leave temporary hacks without documenting or tracking them.
-   Allow technical debt to accumulate without a reason or plan.

------------------------------------------------------------------------

# 20. Configuration and Constants

**DO:**

-   Give meaningful names to important constants.
-   Keep environment-specific configuration separate from business
    logic.
-   Centralize configuration that genuinely has a single source of
    truth.

**DO NOT:**

-   Scatter magic numbers and strings throughout the code.
-   Hard-code environment-specific URLs, ports, credentials, or feature
    settings.
-   Create a giant global configuration object containing unrelated
    values.

------------------------------------------------------------------------

# 21. Concurrency and Resource Management

**DO:**

-   Make ownership of resources explicit.
-   Clean up files, connections, subscriptions, timers, locks, and other
    resources.
-   Consider race conditions when shared mutable state exists.
-   Make concurrent operations safe and intentional.

**DO NOT:**

-   Start background work without considering its lifecycle.
-   Leak resources.
-   Introduce shared mutable state without synchronization where
    required.
-   Assume concurrent operations will execute in a particular order
    unless guaranteed.

------------------------------------------------------------------------

# 22. Dependency Management

**DO:**

-   Prefer established, well-maintained dependencies when they solve a
    real problem.
-   Keep dependencies up to date according to project policy.
-   Minimize unnecessary dependencies.
-   Understand security and licensing implications where applicable.

**DO NOT:**

-   Add a dependency for trivial functionality that can be implemented
    clearly with existing capabilities.
-   Introduce multiple libraries for the same purpose without a clear
    reason.
-   Depend on abandoned or untrusted packages without explicit
    justification.

------------------------------------------------------------------------

# 23. Code Organization

**DO:**

-   Organize code by clear responsibility, feature, or domain.
-   Keep related tests close to the code when the project convention
    supports it.
-   Keep public exports intentional.
-   Maintain a clear dependency structure.

**DO NOT:**

-   Create arbitrary folder hierarchies.
-   Put unrelated functionality into generic shared modules.
-   Expose internal implementation details unnecessarily.
-   Create circular dependencies.

------------------------------------------------------------------------

# 24. Git and Change Management

**DO:**

-   Keep changes focused.
-   Make commits understandable and reviewable.
-   Avoid mixing unrelated refactoring with feature changes.
-   Update tests and documentation when behavior changes.
-   Remove temporary debugging code before committing.

**DO NOT:**

-   Make unnecessarily large, unrelated commits.
-   Commit generated artifacts or local environment files unless
    required.
-   Leave debug statements, temporary credentials, or experimental code
    in production paths.

------------------------------------------------------------------------

# 25. Refactoring

**DO:**

-   Refactor when code is genuinely difficult to understand, test, or
    modify.
-   Keep refactoring changes focused.
-   Preserve existing behavior unless behavior change is intentional.
-   Add or update tests before significant refactoring when practical.

**DO NOT:**

-   Rewrite stable code merely for stylistic preference.
-   Combine large refactors with unrelated feature work.
-   Change behavior accidentally while "cleaning up" code.

------------------------------------------------------------------------

# 26. Common Anti-Patterns to Avoid

The following patterns should trigger additional scrutiny:

-   God classes
-   God functions
-   Massive files
-   Deep nesting
-   Excessive branching
-   Circular dependencies
-   Global mutable state
-   Hidden side effects
-   Copy-pasted business logic
-   Generic utility dumping grounds
-   Premature abstractions
-   Premature optimization
-   Deep inheritance hierarchies
-   Excessive interfaces
-   Excessive wrapper layers
-   Magic numbers and strings
-   Swallowed exceptions
-   Unbounded database queries
-   N+1 queries
-   Missing timeouts on external calls
-   Hard-coded secrets
-   Sensitive information in logs
-   Dead code
-   Commented-out code
-   Untracked TODOs
-   Insecure client-side authorization
-   Tests coupled to implementation details

------------------------------------------------------------------------

# 27. AI Coding Agent Specific Practices

When generating or modifying code, the coding agent should:

1.  Inspect the relevant existing code before introducing new patterns.
2.  Reuse existing functionality where appropriate.
3.  Preserve established project conventions unless there is a clear
    reason to change them.
4.  Avoid unnecessary rewrites.
5.  Avoid introducing abstractions solely to satisfy SOLID or other
    principles.
6.  Consider file/function size as a signal to inspect design, not as a
    mechanical target.
7.  Prefer minimal, focused changes.
8.  Check for duplicate functionality before adding new utilities.
9.  Consider error handling, validation, security, and tests as part of
    the implementation rather than afterthoughts.
10. Avoid changing unrelated code while implementing a requested
    feature.
11. Do not remove existing behavior unless the requirement explicitly
    calls for it.
12. When uncertain between a simple implementation and a complex
    abstraction, prefer the simpler implementation unless the
    requirements justify the abstraction.
13. Follow the repository's existing architecture and conventions over
    generic patterns when they are clearly established and internally
    consistent.
14. Before finalizing a change, review the modified code for the
    anti-patterns listed in this document.

------------------------------------------------------------------------

# 28. Exceptions and Engineering Judgment

These guidelines are defaults and should not override correctness,
security, or legitimate technical requirements.

A deviation is reasonable when:

-   The project architecture requires it.
-   A framework or library imposes a constraint.
-   Performance measurements justify it.
-   The alternative would reduce readability or maintainability.
-   A legacy integration requires a specific approach.
-   The rule does not fit the domain or problem being solved.

When deviating from an important guideline:

-   Keep the deviation as small as practical.
-   Avoid spreading the exception unnecessarily.
-   Document the reason when it is not obvious from the code.
-   Do not introduce a workaround that creates greater long-term
    complexity without justification.

------------------------------------------------------------------------

# 29. Pre-Commit / Pre-PR Review Checklist

Before considering code complete, verify:

## Design

-   [ ] Is the solution as simple as reasonably possible?
-   [ ] Does each module/class/function have a clear responsibility?
-   [ ] Is coupling appropriately limited?
-   [ ] Is cohesion reasonably high?
-   [ ] Are abstractions justified?
-   [ ] Are SOLID principles being followed without over-engineering?
-   [ ] Are there unnecessary layers or design patterns?

## Code Quality

-   [ ] Are files generally below 250 LOC or is there a clear reason
    otherwise?
-   [ ] Are functions generally below 50 LOC or is there a clear reason
    otherwise?
-   [ ] Are names clear and meaningful?
-   [ ] Is duplicated logic avoided?
-   [ ] Is complex control flow understandable?
-   [ ] Are there no obvious dead-code or utility-dumping-ground
    problems?

## Security

-   [ ] Is external input validated?
-   [ ] Are authorization checks performed server-side where required?
-   [ ] Are queries parameterized?
-   [ ] Are secrets excluded from source code?
-   [ ] Is sensitive information excluded from logs?
-   [ ] Are permissions appropriately restricted?

## Reliability

-   [ ] Are errors handled explicitly?
-   [ ] Are retries limited to appropriate operations?
-   [ ] Are external calls given appropriate timeouts?
-   [ ] Are resources cleaned up correctly?
-   [ ] Are concurrent operations safe?

## Performance

-   [ ] Are unnecessary database/network calls avoided?
-   [ ] Are large datasets paginated or bounded?
-   [ ] Are N+1 patterns avoided?
-   [ ] Is optimization based on a real need rather than speculation?

## Testing

-   [ ] Is important business behavior tested?
-   [ ] Are success and failure paths covered?
-   [ ] Are regression tests included for bug fixes where appropriate?
-   [ ] Are tests deterministic and maintainable?

## Maintainability

-   [ ] Does the change follow existing project conventions?
-   [ ] Are comments explaining why rather than obvious behavior?
-   [ ] Is unrelated code untouched?
-   [ ] Are temporary/debugging changes removed?
-   [ ] Is the resulting code easier or at least no harder to understand
    and maintain?

------------------------------------------------------------------------

# 30. Core Principle

When there is a conflict between individual guidelines, prioritize:

1.  **Correctness**
2.  **Security**
3.  **Maintainability**
4.  **Clarity**
5.  **Testability**
6.  **Reliability**
7.  **Performance**
8.  **Consistency with project conventions**
9.  **Conciseness**

Do not optimize for compliance with a single rule at the expense of the
overall quality of the software.
