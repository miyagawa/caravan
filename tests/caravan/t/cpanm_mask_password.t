# caravan: an index URL's password appears nowhere caravan writes: stdout, stderr or the build
# log, while the host does. From cpanminus's xt/mask_password.t (its --no-lwp, --no-curl
# and --no-wget cases chose cpanm's download backend, which caravan doesn't have).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $password = 's3cr3t';

my @cases = (
    # a mirror that serves the release
    ["Mirror works" => 0, "--default-index", "http://username:$password\@cpan.perl.org"],
    # an index that can't be read, ahead of one that can: caravan stops at the first
    # (cpanm went on to the next mirror)
    ["Mirror fails" => 1, "-i", "http://username:$password\@perl.org", "--default-index", "http://username:$password\@cpan.perl.org"],
);

for my $case (@cases) {
    my ($name, $fails, @index) = @$case;
    subtest $name => sub {
        my $app = cli(own_home => 1);
        my $lib = $app->dir->child("lib");
        $app->run("lib", "install", "-L", "lib", "-v", @index, "Try::Tiny");
        if ($fails) {
            isnt $app->exit_code, 0, "the unreadable index fails the install";
            ok !installed_version($lib, "Try-Tiny"), "nothing installed";
        } else {
            is $app->exit_code, 0 or diag $app->stderr;
            ok installed_version($lib, "Try-Tiny"), "installed from the mirror";
        }
        my $log = $app->build_log;
        my $host = $fails ? qr{http://\S*perl\.org} : qr{http://\S*cpan\.perl\.org};
        like $log, $host, "the mirror URL is in the build log";
        unlike $log, qr/$password/, "the password isn't";
        like $app->stderr, $host, "the mirror URL is on stderr";
        unlike $app->stderr, qr/$password/, "the password isn't";
        unlike $app->stdout, qr/$password/, "nor on stdout";
    };
}

done_testing;
