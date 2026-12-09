// [LAYER: UI]
export interface StoreConfig {
  store_name: string;
  tagline: string;
  description: string;
  currency: string;
  hero_title: string;
  hero_subtitle: string;
  accent_color: string;
  support_email: string;
  shipping_flat_rate_cents: number;
  free_shipping_threshold_cents: number;
  tax_rate_bps: number;
  published: boolean;
  updated_at: string;
}

export interface PageSummary {
  slug: string;
  title: string;
  updated_at: string;
}

export interface StorePage {
  slug: string;
  title: string;
  body_markdown: string;
  body_html: string;
  content_hash: string;
  published: boolean;
  updated_at: string;
}

export type ProductStatus = "draft" | "active" | "archived";

export interface Product {
  id: string;
  sku: string;
  title: string;
  slug: string;
  description: string;
  category: string;
  price_cents: number;
  compare_at_price_cents: number | null;
  currency: string;
  stock_quantity: number;
  reserved_quantity: number;
  image_url: string | null;
  tags: string[];
  status: ProductStatus;
  featured: boolean;
  created_at: string;
  updated_at: string;
}

export interface CartItem {
  product_id: string;
  sku: string;
  title: string;
  unit_price_cents: number;
  quantity: number;
  image_url: string | null;
}

export interface Cart {
  id: string;
  owner_key: string;
  items: CartItem[];
  promo_code: string | null;
  discount_cents: number;
  subtotal_cents: number;
  shipping_cents: number;
  tax_cents: number;
  total_cents: number;
  currency: string;
  status: "active" | "checked_out";
  updated_at: string;
}

export interface ShippingAddress {
  full_name: string;
  line1: string;
  line2?: string;
  city: string;
  state: string;
  postal_code: string;
  country: string;
}

export type OrderStatus =
  | "pending"
  | "paid"
  | "processing"
  | "shipped"
  | "delivered"
  | "cancelled"
  | "refunded";

export interface OrderItem {
  product_id: string;
  sku: string;
  title: string;
  unit_price_cents: number;
  quantity: number;
  line_total_cents: number;
}

export interface Order {
  id: string;
  order_number: string;
  user_id: string | null;
  customer_email: string;
  customer_name: string;
  shipping_address: ShippingAddress;
  items: OrderItem[];
  promo_code: string | null;
  subtotal_cents: number;
  discount_cents: number;
  shipping_cents: number;
  tax_cents: number;
  total_cents: number;
  currency: string;
  status: OrderStatus;
  tracking_number: string | null;
  carrier: string | null;
  notes: string | null;
  created_at: string;
  updated_at: string;
}

export interface Promotion {
  code: string;
  description: string;
  discount_type: "percentage" | "fixed_cents";
  value: number;
  min_subtotal_cents: number;
  max_uses: number | null;
  uses_count: number;
  active: boolean;
  created_at: string;
}

export interface PublicUser {
  id: string;
  email: string;
  name: string;
  role: "customer" | "admin";
  created_at: string;
}

export interface PersistenceStats {
  durability_mode: string;
  queue_depth: number;
  queue_cap: number;
  last_commit_latency_us: number;
  ewma_commit_us: number;
  compactions: number;
  wal_records: number;
  wal_bytes: number;
  replayed_records: number;
  truncated_torn_tail_bytes: number;
  authoritative_seq: number;
}

export type WorkloadLane =
  | "checkout"
  | "listings"
  | "media"
  | "catalog_read"
  | "admin_ops"
  | "control_plane";

export interface LaneSaturationSnapshot {
  lane: WorkloadLane;
  max_in_flight: number;
  per_owner_max_in_flight: number;
  in_flight: number;
  peak_in_flight: number;
  admitted_total: number;
  shed_total: number;
  shed_fair_share_total: number;
  shed_timeout_total: number;
  max_wait_ms: number;
  utilization_pct: number;
}

export interface CacheTelemetrySnapshot {
  name: string;
  entries: number;
  bytes: number;
  max_entries: number;
  max_bytes: number;
  hits: number;
  misses: number;
  evictions: number;
  single_flight_coalesced: number;
  epoch: number;
}

export interface WorkloadSaturationReport {
  lanes: LaneSaturationSnapshot[];
  caches: CacheTelemetrySnapshot[];
  total_admitted: number;
  total_shed: number;
}

export interface StreamStageFrame {
  stage: string;
  status: string;
  elapsed_ms: number;
  percent: number;
  message: string;
  detail?: Record<string, unknown>;
}

export interface BulkProductFailure {
  index: number;
  sku: string;
  error: string;
}

export interface BulkCreateProductsResponse {
  created: Product[];
  failed: BulkProductFailure[];
  committed_in_single_fsync: boolean;
  elapsed_ms: number;
}

export function formatMoney(cents: number, currency = "USD"): string {
  const value = (cents / 100).toFixed(2);
  if (currency === "USD") return `$${value}`;
  return `${currency} ${value}`;
}
