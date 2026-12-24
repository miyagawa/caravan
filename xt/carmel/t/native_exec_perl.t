# bead: exec warns when it would run a different perl than the project was installed for
# (PER-81; Carton #98, #128, #213)
use strict;
use Test::More;
use JSON::PP;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();
my $app = cli();
$app->write_cpanfile("requires 'Try::Tiny';\n");
$app->cmd_ok($bead, "install");

my $env = $app->dir->child('.bead/env.json');
my $j = decode_json($env->slurp);
ok $j->{perl}{version} && $j->{perl}{archname} && $j->{perl}{path}, "env.json records the perl";

$app->cmd_ok($bead, "exec", "perl", "-e", "1");
unlike $app->stderr, qr/was installed for perl/, "the same perl: no warning";

# as if installed with another perl
$j->{perl}{version} = "5.8.1";
$j->{perl}{path} = "/nonexistent/perl";
$env->spew(encode_json($j));
$app->cmd_ok($bead, "exec", "perl", "-e", "1");
like $app->stderr, qr/installed for perl 5\.8\.1 .* run `bead install`/, "another perl: a warning";

done_testing;
