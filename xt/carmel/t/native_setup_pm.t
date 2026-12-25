# bead: .bead/Bead/Setup.pm, the project's modules in a plain perl (PER-51)
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
my $dir = $app->dir;

$app->write_cpanfile("requires 'Try::Tiny', '== 0.30';\n");
$app->cmd_ok($bead, "install");
ok -f $dir->child('.bead/Bead/Setup.pm'), "install writes it";

my $perl = sub {
    my $code = shift;
    my $out = `cd $dir && $^X -I.bead -MBead::Setup -MConfig -e '$code' 2>&1`;
    $out;
};
is $perl->('require Try::Tiny; print $Try::Tiny::VERSION'), "0.30", "the project's Try::Tiny, from the artifact repository";
like $perl->('require Try::Tiny; print $INC{q{Try/Tiny.pm}}'), qr{/builds/.*/Try-Tiny-0\.30/}, "loaded from its build";
is $perl->('print scalar grep { $_ eq $Config{sitelibexp} } @INC'), "0", "site_perl is off \@INC";

# `use Bead::Setup` in a script, as with Carmel::Setup
$dir->child('app.pl')->spew("use Bead::Setup;\nuse Try::Tiny;\nprint \$Try::Tiny::VERSION;\n");
is scalar(`cd $dir && $^X -I.bead app.pl 2>&1`), "0.30";

# it follows the snapshot
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->cmd_ok($bead, "install");
is $perl->('require Try::Tiny; print $Try::Tiny::VERSION'), "0.31", "rewritten by the next install";

done_testing;
