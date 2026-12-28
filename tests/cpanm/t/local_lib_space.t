# -L DIR with a space in DIR installs into DIR, as cpanm does (local::lib escapes the
# path in PERL_MM_OPT), not into the directory named by DIR's first word
use strict;
use Test::More;
use Caravan::Test::Cpanm;

my $lib = "$ENV{PERL_CPANM_HOME}/my lib";
my(undef, $err, $exit) = run '-L', $lib, './testdist/Foo-MakeMaker';
is $exit, 0 or diag $err;
ok scalar(glob("'$lib'/lib/perl5/*/.meta/Foo-*/install.json")), "Foo's install record is in '$lib'";

my @in  = glob("'$lib'/lib/perl5/Foo.pm '$lib'/lib/perl5/*/Foo.pm");
my @out = glob("$ENV{PERL_CPANM_HOME}/my/lib/perl5/Foo.pm $ENV{PERL_CPANM_HOME}/my/lib/perl5/*/Foo.pm");
ok scalar(grep -f, @in), "Foo.pm is under '$lib'";
ok !scalar(grep -f, @out), "and not under $ENV{PERL_CPANM_HOME}/my";

done_testing;
