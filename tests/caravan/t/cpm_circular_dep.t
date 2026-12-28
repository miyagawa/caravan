# caravan: a runtime-only dependency cycle (One -> Two -> Three -> One) installs, since none
# of the three needs another to build. From cpm's t/31_circular_dep.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# cpm refuses the cycle; caravan builds and installs all three
my $app = cli();
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", "CPAN::Test::Dummy::Perl5::Make::CircDepeOne", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok grep(/^File-pushd-/, keys %{ installed($lib) }), "File-pushd installed";
ok module_file($lib, "File::pushd");
for my $n (qw(One Two Three)) {
    ok module_file($lib, "CPAN::Test::Dummy::Perl5::Make::CircDepe$n"), "CircDepe$n installed";
}
note $app->stderr;

done_testing;
