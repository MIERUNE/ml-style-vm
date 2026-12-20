; Binary64 model of the single-threshold rewrites in compiler/bytecode.rs
; (Ranges::build), constraints/mod.rs and constraints/property.rs.
; Search for a counterexample. x and y may include infinities and NaNs.
(set-logic QF_FPBV)
(define-sort Bits () (_ BitVec 64))
(define-sort F () (_ FloatingPoint 11 53))
(define-fun decode ((b Bits)) F ((_ to_fp 11 53) b))
(declare-const bits Bits)
(define-fun n () F (decode bits))
(assert (and (not (fp.isNaN n)) (not (fp.isInfinite n))))
; Adjacent encodings on the same side of zero have opposite order for
; negative numbers. Both zeros have the same two numerical neighbours.
(define-fun up () F (decode
  (ite (fp.isZero n) #x0000000000000001
    (ite (fp.isNegative n) (bvsub bits (_ bv1 64)) (bvadd bits (_ bv1 64))))))
(define-fun down () F (decode
  (ite (fp.isZero n) #x8000000000000001
    (ite (fp.isNegative n) (bvadd bits (_ bv1 64)) (bvsub bits (_ bv1 64))))))
(declare-const x F)
(declare-const y F)

; Closed property bounds for positive order tests. Negation would admit NaN.
(define-fun property-bounds () Bool
  (and (= (fp.lt x n) (fp.leq x down))
       (= (fp.gt x n) (fp.geq x up))))

; Half-open zoom ranges before intersection with the caller's domain.
; An unordered zoom is outside every such domain.
(define-fun zoom-bounds () Bool
  (=> (not (fp.isNaN x))
    (and (= (fp.leq x n) (fp.lt x up))
         (= (fp.gt x n) (fp.geq x up))
         (= (fp.eq x n) (and (fp.geq x n) (fp.lt x up)))
         (= (not (fp.eq x n)) (or (fp.lt x n) (fp.geq x up))))))

; Substituting a bucket representative must preserve the original predicate.
; Unordered inputs have a separate bucket. Each rule uses only its own cuts.
(define-fun same-at ((cut F)) Bool (= (fp.lt x cut) (fp.lt y cut)))
(define-fun buckets () Bool
  (=> (= (fp.isNaN x) (fp.isNaN y))
    (and (=> (same-at n)
             (and (= (fp.lt x n) (fp.lt y n)) (= (fp.geq x n) (fp.geq y n))))
         (=> (same-at up)
             (and (= (fp.leq x n) (fp.leq y n)) (= (fp.gt x n) (fp.gt y n))))
         (=> (and (same-at n) (same-at up)) (= (fp.eq x n) (fp.eq y n))))))

(assert (not (and property-bounds zoom-bounds buckets)))
(check-sat)
