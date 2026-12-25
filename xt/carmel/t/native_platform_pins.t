# bead: entries another OS or perl needs survive `bead install` here (PER-47). A dist's prereqs
# can depend on the platform (File::HomeDir needs Mac::SystemDirectory on macOS only), so this
# machine doesn't reach them. Here the "other platform" is a hand-made edge: the snapshot says
# Test-Fatal requires Class::Method::Modifiers, and pins it, though Test::Fatal doesn't need it.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();

my $app = cli(clean => 1);
my $snapfile = $app->dir->child('cpanfile.snapshot');
$app->write_cpanfile("requires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");

my $snap = $snapfile->slurp;
like $snap, qr/^  Test-Fatal-/m, "Test-Fatal is pinned";
my $other = <<'EOF';
  Class-Method-Modifiers-2.15
    pathname: E/ET/ETHER/Class-Method-Modifiers-2.15.tar.gz
    provides:
      Class::Method::Modifiers 2.15
    requirements:
      ExtUtils::MakeMaker 0
      perl 5.006
EOF
$snap =~ s/^(  Test-Fatal-)/$other$1/m;
$snap =~ s/^(  Test-Fatal-\S+\n(?:    .*\n)*?    requirements:\n)/$1      Class::Method::Modifiers 2.15\n/m or die "no Test-Fatal requirements";
$snapfile->spew($snap);

for my $run (1, 2) {
    $app->cmd_ok($bead, "install");
    unlike $app->stdout, qr/Class-Method-Modifiers/, "run $run: nothing installs it here";
    my $now = $snapfile->slurp;
    like $now, qr/^  Class-Method-Modifiers-2\.15$/m, "run $run: the other platform's pin stays";
    like $now, qr/^  Test-Fatal-\S+\n(?:    .*\n)*?      Class::Method::Modifiers 2\.15$/m, "run $run: and so does the edge to it";
}

$app->cmd_ok($bead, "install", "--frozen");

# the cpanfile drops Test::Fatal: what only it reached goes too
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");
unlike $snapfile->slurp, qr/Class-Method-Modifiers/, "a dropped requirement lets it go";

done_testing;
