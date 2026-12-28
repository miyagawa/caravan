# caravan: .caravan/Caravan/Setup.pm, the project's modules in a plain perl (PER-51)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


my $app = cli();
my $dir = $app->dir;

$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->run_ok("install");
ok -f $dir->child('.caravan/Caravan/Setup.pm'), "install writes it";

my $perl = sub {
    my $code = shift;
    my $out = `cd $dir && $^X -I.caravan -MCaravan::Setup -MConfig -e '$code' 2>&1`;
    $out;
};
is $perl->('require Try::Tiny; print $Try::Tiny::VERSION'), "0.30", "the project's Try::Tiny, from the artifact repository";
like $perl->('require Try::Tiny; print $INC{q{Try/Tiny.pm}}'), qr{/builds/.*/Try-Tiny-0\.30/}, "loaded from its build";
is $perl->('print scalar grep { $_ eq $Config{sitelibexp} } @INC'), "0", "site_perl is off \@INC";

# `use Caravan::Setup` in a script, as with Carmel::Setup
$dir->child('app.pl')->spew("use Caravan::Setup;\nuse Try::Tiny;\nprint \$Try::Tiny::VERSION;\n");
is scalar(`cd $dir && $^X -I.caravan app.pl 2>&1`), "0.30";

# it follows the snapshot
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->run_ok("install");
is $perl->('require Try::Tiny; print $Try::Tiny::VERSION'), "0.31", "rewritten by the next install";

done_testing;
