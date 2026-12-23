  conv => lhs; arg 1; cbv
  simp [Count.execute,evaluate,Binding.eval,guard,Expr.eval,Cmp.select,List.getD,Count.absWord, BitVec.and_assoc, -BitVec.toInt_sub]
  have rem := Count.residual x DENOMINATOR (by decide)
  have order := Count.magnitudeOrder x DENOMINATOR (by decide)
  simp only [HaleIR.Quantity.divisor] at rem order
  rw [rem, HaleIR.Quantity.halfEven, BitVec.add_comm]
  unfold HaleIR.Quantity.correction
  simp only [HaleIR.Quantity.divisor, BitVec.ofNat_eq_ofNat]
  apply congrArg (fun z => x.sdiv DENOMINATOR + z)
  simp only [← order]
  grind
