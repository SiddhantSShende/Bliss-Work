from __future__ import annotations

from decimal import Decimal

from pydantic import BaseModel, Field, field_validator


class BalanceResponse(BaseModel):
    orgId: str
    balance: int


class ReconcileResponse(BaseModel):
    orgId: str
    storedBalance: int
    computedBalance: int
    matches: bool


class LedgerEntryDTO(BaseModel):
    id: str
    delta: int
    balanceAfter: int
    reason: str
    referenceType: str | None = None
    referenceId: str | None = None
    createdAt: str


class PackageDTO(BaseModel):
    id: str
    name: str
    credits: int
    priceCents: int
    currency: str
    active: bool


class CreatePackageRequest(BaseModel):
    name: str = Field(min_length=1, max_length=200)
    credits: int = Field(gt=0, le=1_000_000)
    priceCents: int = Field(ge=0, le=100_000_000)
    currency: str = Field(default="usd")


class UpdatePackageRequest(BaseModel):
    name: str | None = Field(default=None, min_length=1, max_length=200)
    credits: int | None = Field(default=None, gt=0, le=1_000_000)
    priceCents: int | None = Field(default=None, ge=0, le=100_000_000)
    active: bool | None = None


class PricingEntryDTO(BaseModel):
    key: str
    value: object
    updatedAt: str
    updatedBy: str | None = None


class UpdatePricingRequest(BaseModel):
    value: object


class QuoteRequest(BaseModel):
    credits: int = Field(gt=0, le=1_000_000)
    displayCurrency: str | None = Field(default=None, max_length=8)


class QuoteResponse(BaseModel):
    credits: int
    baseUsd: str
    baseInr: str
    gstInr: str
    totalPayableInr: str
    displayCurrency: str | None = None
    displayCurrencyAmount: str | None = None
    fxRate: str
    fxSource: str
    minCredits: int


class InitiatePurchaseRequest(BaseModel):
    credits: int = Field(gt=0, le=1_000_000)
    displayCurrency: str | None = Field(default=None, max_length=8)


class ConfirmPurchaseRequest(BaseModel):
    razorpayOrderId: str
    razorpayPaymentId: str
    razorpaySignature: str


class PurchaseResponse(BaseModel):
    id: str
    status: str
    credits: int
    baseInrCents: int
    gstInrCents: int
    totalPayableInrCents: int
    displayCurrency: str | None = None
    displayCurrencyAmount: str | None = None
    gatewayOrderId: str | None = None
    razorpayKeyId: str | None = None
    gatewayEnabled: bool
    idempotencyKey: str | None = None


class DonationRequest(BaseModel):
    """Only the amount. The currency is always USD, the provider is always BlissWork's own Razorpay account, and
    the donor and organisation come from the authenticated session; none of them is read from this body. The cap
    that applies is DONATION_MAX_USD (routes/donations.py); 1,000,000 is a hard ceiling for the schema itself.
    Parsed as Decimal and required to be whole cents, then stored as integer cents: no float ever touches money."""

    amountUsd: Decimal = Field(ge=Decimal("1"), le=Decimal("1000000"))

    @field_validator("amountUsd")
    @classmethod
    def validate_cent_precision(cls, value: Decimal) -> Decimal:
        if not value.is_finite():
            raise ValueError("donation amount must be a finite number")
        if value.as_tuple().exponent < -2:
            raise ValueError("donation amount must be in whole cents")
        return value


class DonationResponse(BaseModel):
    id: str
    # pending | processing | completed | failed | cancelled | partially_refunded | refunded | disputed
    status: str
    amountUsd: str
    amountMinor: int
    currency: str
    amountRefundedMinor: int = 0
    # Legacy rows paid on AEIV's hosted checkout (read-only history).
    aeivReference: str | None = None
    # Razorpay's payment id once the donation is confirmed: the "transaction reference" the donor sees.
    transactionReference: str | None = None
    createdAt: str
    completedAt: str | None = None
    updatedAt: str
    # "razorpay_usd" = BlissWork-owned Razorpay USD order (current); "aeiv" and "razorpay" are history only.
    provider: str = "razorpay_usd"
    failureReason: str | None = None
    disputeStatus: str | None = None
    receiptAvailable: bool = False
    hasOrder: bool = False


class DonationVerifyRequest(BaseModel):
    """What Razorpay Checkout hands the browser after a payment attempt. Never trusted: the server recomputes the
    HMAC with its own order id and then asks Razorpay what actually happened."""

    razorpayOrderId: str = Field(min_length=8, max_length=64)
    razorpayPaymentId: str = Field(min_length=8, max_length=64)
    razorpaySignature: str = Field(min_length=16, max_length=256)


class DonationRefundRequest(BaseModel):
    """Platform-operator refund. `amountMinor` omitted = refund everything still refundable."""

    amountMinor: int | None = Field(default=None, ge=1, le=100_000_000)
    reason: str = Field(min_length=1, max_length=500)
    idempotencyKey: str = Field(min_length=1, max_length=100)

