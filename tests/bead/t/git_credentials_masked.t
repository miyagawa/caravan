# bead: a git URL's password or token (https://user:PASSWORD@host, https://TOKEN@host) is
# masked wherever bead shows the URL: on the terminal, in JSON events and in build.log.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use File::Find ();

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;

# nothing listens on port 1: the clone fails at once
my @urls = ("https://alice:s3cretPW\@127.0.0.1:1/priv.git", "https://t0kenVALUE\@127.0.0.1:1/other.git");

my $leaks = sub {
    my($what) = @_;
    my @found;
    File::Find::find(sub {
        return unless -f $_ && $_ ne 'cpanfile';
        open my $fh, '<', $_ or return;
        local $/;
        my $text = <$fh>;
        push @found, $File::Find::name if $text =~ /s3cretPW|t0kenVALUE/;
    }, "$dir");
    is_deeply \@found, [], "no file has the credentials ($what)";
};

$app->cmd($bead, "cpanm", "-L", "lib", @urls);
isnt $app->exit_code, 0, "the clones fail";
my $out = $app->stdout . $app->stderr;
unlike $out, qr/s3cretPW|t0kenVALUE/, "not on the terminal" or diag $out;
like $out, qr{https://alice:\*\*\*\*\*\@127\.0\.0\.1:1/priv\.git}, "the password is masked";
like $out, qr{https://\*\*\*\*\*\@127\.0\.0\.1:1/other\.git}, "the token is masked";
$leaks->("cpanm");

{
    local $ENV{BEAD_EVENTS} = "json";
    $app->cmd($bead, "cpanm", "-L", "lib", $urls[0]);
}
unlike $app->stdout . $app->stderr, qr/s3cretPW/, "not in the JSON events" or diag $app->stdout;
like $app->stdout, qr/"event":"started"/, "events were printed";

$app->write_cpanfile("requires 'Priv', git => '$urls[0]';\n");
$app->cmd($bead, "install", "-v");
isnt $app->exit_code, 0, "the install fails";
unlike $app->stdout . $app->stderr, qr/s3cretPW/, "bead install doesn't show it" or diag $app->stderr;
$leaks->("bead install");

done_testing;
