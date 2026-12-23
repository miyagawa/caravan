use strict;
use Copper::XT::Cpanm;
site_perl_required();
use Test::More;

run '--test-only', './testdist/CPAN-Dummy-Test-NonInteractive';
like last_build_log, qr/Result: PASS/;

done_testing;
