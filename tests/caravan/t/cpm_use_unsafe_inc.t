# caravan: a dist's x_use_unsafe_inc sets PERL_USE_UNSAFE_INC for its tests. From cpm's
# t/34_use_unsafe_inc.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $lib = $app->dir->child("lib");

# its tests fail with . in @INC
$app->run("lib", "install", "-L", "lib", "-t", 'CPAN::Test::Dummy::Perl5::UseUnsafeINC::Fail@0.04');
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "CPAN-Test-Dummy-Perl5-UseUnsafeINC-Fail"), "0.04";
like $app->build_log, qr/Distribution opts in x_use_unsafe_inc: 0/;
note $app->build_log;

# its tests need . in @INC
$app->run("lib", "install", "-L", "lib", "-t", 'CPAN::Test::Dummy::Perl5::UseUnsafeINC::One@0.01');
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "CPAN-Test-Dummy-Perl5-UseUnsafeINC-One"), "0.01";
like $app->build_log, qr/Distribution opts in x_use_unsafe_inc: 1/;
note $app->build_log;

done_testing;
